//! The QQL HTTP API (docs/spec/qql.md §6): `POST /api/qql/run` checks a query, runs it as a
//! job of the Service's scheduler and appends the run to the query history. The MCP tool
//! `qql_run` (`crate::explore`) is a client of it, so the screen and the AI go through one
//! implementation.

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use qrp_data::View;
use qrp_data::schedule::{Priority, Weight};
use qrp_qql::fx_trial_vary::BLOCK;
use qrp_qql::{Entry, History, QqlError};
use serde_json::{Map, Value, json};

use crate::clock;
use crate::features::{self, Previews};
use crate::http::Response;
use crate::strategies;

type Answer = Result<Response, Response>;

/// A sweep that is going (`fx_trial_vary`, or a streamed `instruments` with `sample`): what `GET /api/qql/jobs` says of it, and the
/// flag `POST /api/qql/jobs/<job>/cancel` raises to stop it (docs/spec/qql.md §2.11c).
struct Going {
    job: u64,
    kind: &'static str,
    /// The runs of the sweep. Of an `instruments`: the points planned (those done, those
    /// of the stage going and the most the later stages may add), as its stream's
    /// `planned_runs`, so that `done` never passes it.
    total: AtomicUsize,
    done: AtomicUsize,
    /// With `assets`: the runs tried on one pair or another, counted as each ends (a run's row
    /// comes only when every pair has tried it), so the screen can show the sweep moving.
    tried: AtomicUsize,
    begun: Instant,
    stop: AtomicBool,
    /// Whether the sweep has stages of `narrow` (it can be finished early then), and whether
    /// `POST /api/qql/jobs/<job>/finish` asked for that.
    narrows: bool,
    finish: AtomicBool,
}

/// The sweeps going now, by their number. A sweep is here from before it waits for its turn
/// until its answer is made.
static GOING: Mutex<Vec<Arc<Going>>> = Mutex::new(Vec::new());
static NEXT_JOB: AtomicU64 = AtomicU64::new(1);

/// A sweep among [`GOING`] for as long as this is held.
struct Listed(Arc<Going>);

impl Going {
    fn begin(vary: &qrp_qql::fx_trial_vary::FxTrialVary) -> Listed {
        Going::list("fx_trial_vary", vary.points.len(), vary.narrow.is_some())
    }

    /// `narrows`: whether the sweep can be finished early (`finish`).
    fn list(kind: &'static str, total: usize, narrows: bool) -> Listed {
        let going = Arc::new(Going {
            job: NEXT_JOB.fetch_add(1, Ordering::Relaxed),
            kind,
            total: AtomicUsize::new(total),
            done: AtomicUsize::new(0),
            tried: AtomicUsize::new(0),
            begun: Instant::now(),
            stop: AtomicBool::new(false),
            narrows,
            finish: AtomicBool::new(false),
        });
        GOING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::clone(&going));
        Listed(going)
    }

    fn said(&self) -> Value {
        json!({
            "job": self.job,
            "kind": self.kind,
            "total_runs": self.total.load(Ordering::Relaxed),
            "done": self.done.load(Ordering::Relaxed),
            "elapsed_ms": self.begun.elapsed().as_millis() as u64,
            "cancel_requested": self.stop.load(Ordering::Relaxed),
            "finish_requested": self.finish.load(Ordering::Relaxed),
        })
    }
}

impl Drop for Listed {
    fn drop(&mut self) {
        GOING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|going| going.job != self.0.job);
    }
}

/// `GET /api/qql/jobs`: the sweeps going now.
fn jobs() -> Answer {
    let going = GOING.lock().unwrap_or_else(|e| e.into_inner());
    let jobs: Vec<Value> = going.iter().map(|going| going.said()).collect();
    Ok(Response::json(200, &json!({"jobs": jobs})))
}

/// `POST /api/qql/jobs/<job>/cancel`: asks the sweep to stop. It stops before the next runs
/// it would begin, and its own answer is then `QQL_CANCELLED`.
fn cancel(job: &str) -> Answer {
    let going = GOING.lock().unwrap_or_else(|e| e.into_inner());
    let found = job
        .parse::<u64>()
        .ok()
        .and_then(|job| going.iter().find(|going| going.job == job));
    match found {
        Some(going) => {
            going.stop.store(true, Ordering::Relaxed);
            Ok(Response::json(200, &going.said()))
        }
        None => Err(Response::error(
            404,
            "QQL_JOB_NOT_FOUND",
            "その番号の実行は、いま流れていません（終わったか、番号が違います）",
        )),
    }
}

/// `POST /api/qql/jobs/<job>/finish`: asks a sweep with `narrow` to add no more stages. The
/// stage going is run to its end, the places are held once (with `hold`), and the answer is
/// that of the same query with as many stages as were done (its `query` and `query_id` say
/// so, and it is kept in the history as that query).
fn finish(job: &str) -> Answer {
    let going = GOING.lock().unwrap_or_else(|e| e.into_inner());
    let found = job
        .parse::<u64>()
        .ok()
        .and_then(|job| going.iter().find(|going| going.job == job));
    match found {
        Some(going) if going.narrows => {
            going.finish.store(true, Ordering::Relaxed);
            Ok(Response::json(200, &going.said()))
        }
        Some(_) => Err(Response::error(
            409,
            "QQL_JOB_NOT_STAGED",
            "この実行には narrow の段がないので、途中で切り上げられません（止めるには cancel）",
        )),
        None => Err(Response::error(
            404,
            "QQL_JOB_NOT_FOUND",
            "その番号の実行は、いま流れていません（終わったか、番号が違います）",
        )),
    }
}

/// Who may be named as the caller of a run.
const CALLERS: [&str; 3] = ["screen", "ai", "cli"];

pub fn route(
    data_root: &Path,
    previews: &Arc<Previews>,
    method: &str,
    segments: &[&str],
    body: &Value,
) -> Option<Answer> {
    let saved = |which| Read {
        data_root,
        previews,
        which,
    };
    Some(match (method, segments) {
        (_, ["sweeps", rest @ ..]) => {
            return crate::qql_sweep::route(data_root, previews, method, rest, body);
        }
        ("POST", ["run"]) => run(data_root, previews, body),
        ("POST", ["window"]) => window(data_root, previews, body),
        ("GET", ["jobs"]) => jobs(),
        ("POST", ["jobs", job, "cancel"]) => cancel(job),
        ("POST", ["jobs", job, "finish"]) => finish(job),
        ("GET", ["results", id]) => result(&saved(Saved::Latest(id))),
        ("GET", ["runs", id]) => result(&saved(Saved::Run(id))),
        ("GET", ["results", id, "charts"]) => charts(&saved(Saved::Latest(id))),
        ("GET", ["results", id, "charts", chart]) => {
            chart_definition(&saved(Saved::Latest(id)), chart)
        }
        ("GET", ["runs", id, "fx_day", day]) => fx_day(&saved(Saved::Run(id)), day, None),
        ("GET", ["runs", id, "fx_day", day, frame]) => {
            fx_day(&saved(Saved::Run(id)), day, Some(frame))
        }
        ("GET", ["runs", id, "charts"]) => charts(&saved(Saved::Run(id))),
        ("GET", ["runs", id, "charts", file]) => {
            match file.strip_suffix(".png").map(str::parse::<usize>) {
                Some(Ok(n)) => chart_image(&saved(Saved::Run(id)), n),
                Some(Err(_)) => Err(Response::error(404, "NOT_FOUND", "no such API")),
                None => chart_definition(&saved(Saved::Run(id)), file),
            }
        }
        _ => return None,
    })
}

/// A read of a saved result: which one.
struct Read<'a> {
    data_root: &'a Path,
    previews: &'a Previews,
    which: Saved<'a>,
}

/// A refused query's answer: `{"error": {code, message}}`, and for `DSL_INSUFFICIENT_HISTORY`
/// also `earliest_from` (the first day a period can start on, or null when no start works).
fn failure(error: QqlError) -> Response {
    let mut body = json!({"error": {"code": error.code, "message": error.message}});
    if let Some(day) = &error.earliest_from {
        body["error"]["earliest_from"] = json!(day);
    }
    Response::json(status(error.code), &body)
}

fn status(code: &str) -> u16 {
    match code {
        "SETTINGS_REQUIRED" => 409,
        "QQL_OLD_QUERY_FORM" => 410,
        "QQL_INTERNAL" | "QQL_HISTORY_UNREADABLE" | "DATA_PLANE_UNAVAILABLE" => 500,
        _ => 400,
    }
}

/// What a run made: the query's id and canonical form, its result, and the series its page
/// draws.
type Evaluated = (String, Value, Value, Value);

/// What `deflate` counts besides a query's own runs: the different runs of the same saved
/// Strategy that earlier successful `portfolio` queries of the history tried, those before
/// the run `before` when it is run again from its line (so that run again it counts what it
/// counted), all of them otherwise. A line that cannot be used (it does not parse, or its
/// query cannot be compiled again) is counted in `lines_unreadable`, and the result then
/// gives no DSR; a history that cannot be read at all stops the query (an empty history
/// would read as "nothing was tried before").
fn prior_trials(
    data_root: &Path,
    portfolio: &qrp_qql::portfolio::Portfolio,
    before: Option<&str>,
) -> Result<qrp_qql::portfolio::Prior, QqlError> {
    let mut prior = qrp_qql::portfolio::Prior::default();
    // A definition written in the query names no saved Strategy: nothing to count, and the
    // history need not be read.
    if !portfolio.named && before.is_none() {
        return Ok(prior);
    }
    use std::ops::ControlFlow;
    let unreadable = |e: std::io::Error| {
        QqlError::new(
            "QQL_HISTORY_UNREADABLE",
            format!("試した数の帳面を読めないので、試した数を数えられません（deflate）: {e}"),
        )
    };
    let history = History::new(data_root);
    // The history is read one line at a time, and only the lines that can matter are parsed
    // (it is tens of megabytes, mostly of other kinds).
    // Run again from its line, the query is the line's canonical form, whose `source` is the
    // one the first run recorded: believed unless the line says its strategy was a definition
    // written in the query.
    let rerun = match before {
        None => false,
        Some(run) => {
            let mut named = true;
            history
                .each_with(run, &mut |line| {
                    if line["run_id"].as_str() == Some(run) {
                        named = line["named"].as_bool() != Some(false);
                        return ControlFlow::Break(());
                    }
                    ControlFlow::Continue(())
                })
                .map_err(unreadable)?;
            named
        }
    };
    let Some(family) = portfolio.family(rerun) else {
        return Ok(prior);
    };
    prior.family = Some(family.to_owned());
    let mut seen = std::collections::HashSet::new();
    // The ledger of tries holds what the count reads of every earlier run (qql.md §5).
    let (rows, torn) = tried_rows(data_root).map_err(unreadable)?;
    for row in &rows {
        if before.is_some() && row["run_id"].as_str() == before {
            break;
        }
        // A line that could not be read may have been a try.
        if row["kind"] == qrp_qql::tried::UNREADABLE {
            prior.lines_unreadable += 1;
        }
        qrp_qql::tried::count_portfolio(&mut prior, &mut seen, family, row);
    }
    prior.lines_unreadable += torn;
    Ok(prior)
}

/// The trial keys of the runs of a `portfolio` query of the history under the Settings its
/// line ran with (null: it recorded none); `None` when the query cannot be compiled again.
fn trial_keys(data_root: &Path, query: &Value, settings: &Value) -> Option<Vec<Option<String>>> {
    let earlier = qrp_qql::portfolio::compile(query, &|strategy| {
        strategies::portfolio_definition(data_root, strategy)
    })
    .ok()?;
    Some(earlier.trial_keys(settings_of(settings).as_ref()))
}

/// The rows the query history gives for the ledger of tries, in its order: a row per counted
/// run ([`qrp_qql::tried::row`]), and one that says so per line that does not parse (it may
/// have been a try).
fn rows_of_history(data_root: &Path) -> std::io::Result<Vec<Value>> {
    use std::io::BufRead;
    let file = match std::fs::File::open(History::new(data_root).path()) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let keys = |query: &Value, settings: &Value| trial_keys(data_root, query, settings);
    let mut made = Vec::new();
    for line in std::io::BufReader::new(file).lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(&line) {
            Ok(line) => made.extend(qrp_qql::tried::row(&line, &keys, None)),
            Err(_) => made.push(json!({"kind": qrp_qql::tried::UNREADABLE})),
        }
    }
    Ok(made)
}

/// The ledger of tries of a data root, first made from the query history where the runs of
/// before the ledger are only there (once per data root: `qql/tried.rebuilt` says it was
/// done). Every reader and writer of the ledger in this process comes through here, one at a
/// time, so no run is written while the ledger is made.
fn tried_ledger_of(data_root: &Path) -> std::io::Result<qrp_qql::tried::Ledger> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let ledger = qrp_qql::tried::Ledger::new(data_root);
    let done = data_root.join("qql").join("tried.rebuilt");
    if !done.exists() {
        if History::new(data_root).path().exists() {
            ledger.replace(&rows_of_history(data_root)?)?;
        }
        std::fs::create_dir_all(data_root.join("qql"))?;
        std::fs::write(&done, b"")?;
    }
    Ok(ledger)
}

/// The ledger's rows, and how many of its lines did not parse.
fn tried_rows(data_root: &Path) -> std::io::Result<(Vec<Value>, usize)> {
    tried_ledger_of(data_root)?.rows()
}

/// `quantsdig qql-tried <check | rebuild>`: the ledger of tries beside the rows the history
/// gives (docs/spec/qql.md §5). `check` counts where the two differ and writes nothing;
/// `rebuild` writes the history's rows in place of the ledger. Only counts are said.
pub fn tried_ledger(data_root: &Path, rebuild: bool) -> std::io::Result<String> {
    let made = rows_of_history(data_root)?;
    let unreadable = |rows: &[Value]| {
        rows.iter()
            .filter(|row| row["kind"] == qrp_qql::tried::UNREADABLE)
            .count()
    };
    let torn = unreadable(&made);
    let ledger = qrp_qql::tried::Ledger::new(data_root);
    if rebuild {
        ledger.replace(&made)?;
        // Made from the history by hand: the next use need not make it again.
        std::fs::write(data_root.join("qql").join("tried.rebuilt"), b"")?;
        return Ok(format!(
            "wrote {} rows from the history ({torn} lines of the history unreadable)",
            made.len() - torn
        ));
    }
    let (kept, broken) = ledger.rows()?;
    let by_run = |rows: &[Value]| -> std::collections::HashMap<String, Value> {
        rows.iter()
            .filter(|row| row["kind"] != qrp_qql::tried::UNREADABLE)
            .map(|row| {
                (
                    row["run_id"].as_str().unwrap_or_default().to_owned(),
                    row.clone(),
                )
            })
            .collect()
    };
    let (history, written) = (by_run(&made), by_run(&kept));
    let missing = history
        .keys()
        .filter(|run| !written.contains_key(*run))
        .count();
    let extra = written
        .keys()
        .filter(|run| !history.contains_key(*run))
        .count();
    let different = history
        .iter()
        .filter(|(run, row)| written.get(*run).is_some_and(|kept| kept != *row))
        .count();
    Ok(format!(
        "history: {} rows ({torn} lines unreadable); ledger: {} rows ({} lines unreadable); in the history only: {missing}; in the ledger only: {extra}; different: {different}",
        made.len() - torn,
        kept.len() - unreadable(&kept),
        broken + unreadable(&kept),
    ))
}

/// What the history says was tried before an `fx_trial_vary`, of its family (the same rules):
/// the other successful queries, those before the run `before` when it is run again from its
/// line. A history that cannot be read stops the query (an empty one would read as "nothing
/// was tried before").
fn tried_before(
    data_root: &Path,
    vary: &qrp_qql::fx_trial_vary::FxTrialVary,
    before: Option<&str>,
) -> Result<qrp_qql::fx_trial_vary::Before, QqlError> {
    let mut counted = qrp_qql::fx_trial_vary::Before::default();
    let Some(own) = qrp_qql::fx_trial_vary::tried(&vary.canonical) else {
        return Ok(counted);
    };
    let mut seen = std::collections::HashSet::from([vary.id.clone()]);
    let (rows, torn) = tried_rows(data_root).map_err(|e| {
        QqlError::new(
            "QQL_HISTORY_UNREADABLE",
            format!("試した数の帳面を読めないので、試した数を数えられません（fx_trial_vary）: {e}"),
        )
    })?;
    for row in &rows {
        if before.is_some() && row["run_id"].as_str() == before {
            break;
        }
        if row["kind"] == qrp_qql::tried::UNREADABLE {
            counted.lines_unreadable += 1;
        }
        qrp_qql::tried::count_fx(&mut counted, &mut seen, &own, row);
    }
    counted.lines_unreadable += torn;
    Ok(counted)
}

/// The Sharpe ratios a `deflate` result holds, as a history line keeps them (`None` for a result
/// without any).
fn sharpes_of(result: &Value) -> Option<Value> {
    let deflated = result.get("deflated")?;
    let runs: Vec<Value> = deflated["runs"]
        .as_array()?
        .iter()
        .filter(|run| run["trial"].is_string() && run["sharpe_daily"].is_f64())
        .map(|run| json!({"trial": run["trial"], "sharpe_daily": run["sharpe_daily"]}))
        .collect();
    (!runs.is_empty()).then(|| json!({"sample": deflated["sample"], "runs": runs}))
}

/// Whether a `portfolio` query's strategy names a saved version (and not a definition written in
/// the query, whose `source` is only what its caller wrote); `None` for any other query.
fn names_a_saved_version(query: &Value) -> Option<bool> {
    (query["kind"] == "portfolio").then(|| query["strategy"].get("definition").is_none())
}

/// A new `portfolio` query names its Settings (the budget and the minimum lots) in every run:
/// they decide the computation, so they are conditions of the query and are not left to the
/// Service's (docs/spec/qql.md). The Service's Settings are only what the screen offers as the
/// first value of its fields, and the answer says them so that a caller can copy them. A line of
/// the history from before is not asked: it is run again with the Settings it recorded.
fn require_settings(
    portfolio: &qrp_qql::portfolio::Portfolio,
    service: Option<&qrp_dsl::Settings>,
) -> Result<(), QqlError> {
    let missing = portfolio.runs_without_settings();
    if missing.is_empty() {
        return Ok(());
    }
    let offered = service.map_or_else(
        || "データ設定に保存された値はありません".to_owned(),
        |s| {
            let budget = if s.target_gross_budget_jpy == qrp_dsl::NO_BUDGET_CAP {
                "Strategyの現金に追従".to_owned()
            } else {
                format!("{} 円", s.target_gross_budget_jpy)
            };
            format!(
                "いまのデータ設定は予算 {budget}・最低単元数 {} です（画面の入力欄の初期値。ここから写してください）",
                s.minimum_purchasable_lots
            )
        },
    );
    Err(QqlError::new(
        "QQL_SETTINGS_REQUIRED",
        format!(
            "portfolio の買付対象の条件（予算と最低単元数）は省略できません（{}本のrunに指定がありません）。問い合わせの settings に {{\"target_gross_budget_jpy\": 予算, \"minimum_purchasable_lots\": 最低単元数}}（予算を現金に追従させるときは {{\"budget_follows_cash\": true, \"minimum_purchasable_lots\": 最低単元数}}）を書くか、vary の patches の settings でrunごとに振ってください。{offered}",
            missing.len()
        ),
    ))
}

/// An `fx_trial` query compiled, the rules of one that names a saved Strategy
/// (`"strategy": {"id", "version"?}`, docs/spec/qql.md §2.11) taken from its script: `asset`,
/// `frame`, `let`, `long` and `short` are the script's, and one of them written beside
/// `strategy` must be the script's own (a run read again from its history names both). The
/// version left out is the latest; the canonical form names the one used.
///
/// `"strategy": {"definition": {"script"}}` is a script that is not saved, read the same
/// way: the canonical form is then the rules written out and names no Strategy (the same
/// query, id and result as the rules written by hand).
pub(crate) fn fx_trial_query(
    data_root: &Path,
    query: &Value,
) -> Result<qrp_qql::fx_trial::FxTrial, QqlError> {
    let Some(named) = query.get("strategy").filter(|s| !s.is_null()) else {
        return qrp_qql::fx_trial::compile(query);
    };
    let invalid = |message: String| QqlError::new("QQL_INVALID_QUERY", message);
    if let Some(written) = named.get("definition") {
        let script = written["script"]
            .as_str()
            .filter(|_| named.as_object().is_some_and(|named| named.len() == 1))
            .ok_or_else(|| {
                invalid(
                    "strategy.definition は {\"script\": 為替のscript} です（id・version とは一緒に書きません）"
                        .into(),
                )
            })?;
        return fx_trial_of_script(query, script, "書かれた", None);
    }
    let id = named["id"].as_str().ok_or_else(|| {
        invalid("strategy は {\"id\": 保存したStrategyのid, \"version\": 版}、または {\"definition\": {\"script\": 為替のscript}} です".into())
    })?;
    let store = qrp_strategy::StrategyStore::new(crate::fx_synthetic::definitions_root(data_root));
    let missing = || {
        QqlError::new(
            "STRATEGY_NOT_FOUND",
            format!("Strategy {id} のその版はありません"),
        )
    };
    let version = match &named["version"] {
        Value::Null => store
            .saved_times(id)
            .ok()
            .and_then(|saved| saved.iter().map(|(n, _)| *n).max())
            .ok_or_else(missing)?,
        other => other
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| invalid("strategy.version は版の番号（整数）です".into()))?,
    };
    let saved = store.get(id, version).map_err(|_| missing())?;
    fx_trial_of_script(
        query,
        &saved.script,
        &format!("Strategy {id} 版{version} の"),
        Some(json!({"id": id, "version": version})),
    )
}

/// [`fx_trial_query`] of the script `script` (`whose` names it in a refusal): `named` is
/// what the canonical form says of where the rules came from (nothing for a script that
/// is not saved).
fn fx_trial_of_script(
    query: &Value,
    script: &str,
    whose: &str,
    named: Option<Value>,
) -> Result<qrp_qql::fx_trial::FxTrial, QqlError> {
    let invalid = |message: String| QqlError::new("QQL_INVALID_QUERY", message);
    if !qrp_strategy::fx_script::is_fx(script) {
        return Err(QqlError::new(
            "STRATEGY_MARKET_JP",
            format!(
                "{whose}scriptは日本株のStrategyです。fx_trial には、market(fx, …) で始まるscriptのStrategyを指定します"
            ),
        ));
    }
    let script = qrp_strategy::fx_script::parse(script).map_err(|found| {
        QqlError::new(
            found.code,
            format!("{whose}scriptを読めません: {}", found.message),
        )
    })?;
    let mut filled = query.clone();
    let object = filled
        .as_object_mut()
        .ok_or_else(|| invalid("query はオブジェクトです".into()))?;
    if script.asset.is_none() && object.get("asset").is_none_or(Value::is_null) {
        return Err(invalid(format!(
            "{whose}scriptはペアを決めていません。asset を書きます（例: \"asset\": \"gmo.fx.usdjpy.m1\"）"
        )));
    }
    // The script's keys as a run of this pair keeps them: its `rate(x, y)` written out
    // (fx_rate.rs). A run read again from its history names the rules so.
    let mut keys = script.trial_keys();
    // The made-up pair is run on any rules, those of a script that names a pair too: its
    // values are invented, and what is seen on it is how the rules move.
    let made_up = object
        .get("asset")
        .and_then(Value::as_str)
        .is_some_and(|asset| qrp_qql::fx::made_up_pair_of(asset).is_some());
    if keys["asset"].is_null() || made_up {
        keys.insert("asset".into(), object["asset"].clone());
    }
    let kept = qrp_qql::fx_rate::written_out(&Value::Object(keys.clone()))?.unwrap_or(Value::Null);
    for (key, value) in script.trial_keys() {
        // The pair of a script that names none is the query's; so is the made-up pair.
        if key == "asset" && (value.is_null() || made_up) {
            continue;
        }
        match object.get(&key) {
            Some(given) if !given.is_null() && *given != value && *given != kept[&key] => {
                return Err(invalid(format!(
                    "strategy を書いた fx_trial では、{key} はscriptの値を使います（書かないか、同じ値にします）"
                )));
            }
            _ => {
                object.insert(key, value);
            }
        }
    }
    match named {
        Some(named) => object.insert("strategy".into(), named),
        None => object.remove("strategy"),
    };
    qrp_qql::fx_trial::compile(&filled)
}

/// An `fx_trial_vary` query compiled. One that names a saved Strategy (`"strategy": {"id",
/// "version"?}`) is written with `auto`: the rules are the script's, and what to vary is
/// found in them. The canonical form is the query written out (the rules with the names in
/// them), so it names no Strategy; what was decided (`auto`) says which one it was.
pub(crate) fn fx_vary_query(
    data_root: &Path,
    query: &Value,
) -> Result<qrp_qql::fx_trial_vary::FxTrialVary, QqlError> {
    let Some(named) = query.get("strategy").filter(|s| !s.is_null()) else {
        return qrp_qql::fx_trial_vary::compile(query);
    };
    let invalid = |message: String| QqlError::new("QQL_INVALID_QUERY", message);
    if query.get("auto").is_none_or(Value::is_null) {
        return Err(invalid(
            "fx_trial_vary の strategy は auto と一緒に書きます（例: \"auto\": {}。保存したStrategyの規則の数から、振る名前と範囲を決めます。自分で名前を決めるなら、規則を let・long・short に書きます）".into(),
        ));
    }
    let id = named["id"].as_str().ok_or_else(|| {
        invalid("strategy は {\"id\": 保存したStrategyのid, \"version\": 版} です".into())
    })?;
    let store = qrp_strategy::StrategyStore::new(data_root);
    let missing = || {
        QqlError::new(
            "STRATEGY_NOT_FOUND",
            format!("Strategy {id} のその版はありません"),
        )
    };
    let version = match &named["version"] {
        Value::Null => store
            .saved_times(id)
            .ok()
            .and_then(|saved| saved.iter().map(|(n, _)| *n).max())
            .ok_or_else(missing)?,
        other => other
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| invalid("strategy.version は版の番号（整数）です".into()))?,
    };
    let saved = store.get(id, version).map_err(|_| missing())?;
    let script = qrp_strategy::fx_script::parse(&saved.script).map_err(|found| {
        QqlError::new(
            found.code,
            format!("{id} 版{version}のscriptを読めません: {}", found.message),
        )
    })?;
    // A script that declares parameters (`$name: number`) is searched over those alone, each
    // read by its name in the rules (a name the rules already read otherwise gets `_p`), with
    // the range declared for it (`@range`).
    let (script, by_name) = if script.parameters.is_empty() {
        (script, Vec::new())
    } else {
        let taken: Vec<String> = script
            .variables
            .iter()
            .flat_map(|(name, text)| {
                std::iter::once(name.as_str()).chain(
                    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$')),
                )
            })
            .filter(|word| !word.starts_with('$'))
            .map(str::to_owned)
            .collect();
        let by_name: Vec<(String, String)> = script
            .parameters
            .iter()
            .map(|p| {
                let mut written = p.name.clone();
                while taken.contains(&written)
                    || script
                        .parameters
                        .iter()
                        .any(|other| other.name != p.name && other.name == written)
                {
                    written.push_str("_p");
                }
                (p.name.clone(), written)
            })
            .collect();
        let named =
            qrp_strategy::fx_script::parse_naming(&saved.script, &by_name).map_err(|found| {
                QqlError::new(
                    found.code,
                    format!("{id} 版{version}のscriptを読めません: {}", found.message),
                )
            })?;
        (named, by_name)
    };
    let mut filled = query.clone();
    let object = filled
        .as_object_mut()
        .ok_or_else(|| invalid("query はオブジェクトです".into()))?;
    object.remove("strategy");
    if !script.parameters.is_empty() {
        let number = |text: &str| match text.parse::<i64>() {
            Ok(whole) => json!(whole),
            Err(_) => json!(text.parse::<f64>().ok()),
        };
        if object["auto"]
            .get("parameters")
            .is_some_and(|given| !given.is_null())
        {
            return Err(invalid(
                "strategy を書いた fx_trial_vary では、auto の parameters は保存したscriptの `$名前` を使います（書きません）".into(),
            ));
        }
        let given: Vec<Value> = script
            .parameters
            .iter()
            .zip(&by_name)
            .map(|(p, (_, written))| {
                let mut row = json!({"name": written, "value": number(&p.value)});
                if let Some((from, to)) = &p.range {
                    row["from"] = number(from);
                    row["to"] = number(to);
                }
                row
            })
            .collect();
        object["auto"]["parameters"] = json!(given);
        // `names` are the script's own names of the parameters.
        if let Some(names) = object["auto"]
            .get_mut("names")
            .and_then(Value::as_array_mut)
        {
            for name in names {
                if let Some((_, written)) = by_name.iter().find(|(of, _)| name == of) {
                    *name = json!(written);
                }
            }
        }
    }
    for (key, value) in script.trial_keys() {
        if key == "asset" {
            // The pair is the script's; a script that names none is run on the query's
            // `asset` or `assets`.
            let written = ["asset", "assets"]
                .iter()
                .any(|key| object.get(*key).is_some_and(|v| !v.is_null()));
            match (value.is_null(), written) {
                (true, true) => {}
                (true, false) => {
                    return Err(invalid(format!(
                        "Strategy {id} 版{version} はペアを決めていません。asset か assets を書きます（例: \"asset\": \"gmo.fx.usdjpy.m1\"）"
                    )));
                }
                (false, _) if object.get("assets").is_some_and(|v| !v.is_null()) => {
                    return Err(invalid(format!(
                        "Strategy {id} 版{version} はペアを決めています。assets は書けません"
                    )));
                }
                (false, _) => {
                    if object
                        .get("asset")
                        .is_some_and(|given| !given.is_null() && *given != value)
                    {
                        return Err(invalid(
                            "strategy を書いた fx_trial_vary では、asset は保存したscriptの値を使います（書かないか、同じ値にします）".into(),
                        ));
                    }
                    object.insert(key, value);
                }
            }
            continue;
        }
        if object.get(&key).is_some_and(|given| !given.is_null()) {
            return Err(invalid(format!(
                "strategy を書いた fx_trial_vary では、{key} は保存したscriptの値を使います（書きません）"
            )));
        }
        if !value.is_null() {
            object.insert(key, value);
        }
    }
    let mut vary = qrp_qql::fx_trial_vary::compile(&filled)?;
    if let Some(decided) = &mut vary.auto {
        decided["strategy"] = json!({"id": id, "version": version});
    }
    Ok(vary)
}

/// Checks and runs `query` as a job of the scheduler, over `view` and `settings`. `before`
/// is the run it is run again as (see [`prior_trials`]).
fn evaluate(
    data_root: &Path,
    previews: &Previews,
    view: &mut View,
    settings: Option<&qrp_dsl::Settings>,
    query: &Value,
    before: Option<&str>,
    started: Instant,
) -> Result<Evaluated, QqlError> {
    if query["kind"] == "portfolio" {
        qrp_qql::portfolio::compile(query, &|strategy| {
            strategies::portfolio_definition(data_root, strategy)
        })
        .and_then(|mut portfolio| {
            if before.is_none() {
                require_settings(&portfolio, settings)?;
            }
            if portfolio.deflate {
                portfolio.prior = Some(prior_trials(data_root, &portfolio, before)?);
            }
            let scratch = data_root.join("qql").join("scratch").join(format!(
                "{}-{}",
                &portfolio.id[..16],
                clock::now_millis()
            ));
            previews
                .run(Priority::Interactive, Weight::Heavy, |job| {
                    let result =
                        qrp_qql::portfolio::run_with_series(view, settings, &portfolio, &scratch);
                    features::log_job(
                        "qql_run",
                        started,
                        result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                        job,
                    );
                    result
                })
                .map(|(result, series)| (portfolio.id, portfolio.canonical, result, series))
        })
    } else if query["kind"] == "account" {
        qrp_qql::account::compile(query, &|strategy| {
            strategies::portfolio_definition(data_root, strategy)
        })
        .and_then(|account| {
            if before.is_none() {
                for operation in &account.operations {
                    require_settings(&operation.portfolio, settings)?;
                }
            }
            let scratch = data_root.join("qql").join("scratch").join(format!(
                "{}-{}",
                &account.id[..16],
                clock::now_millis()
            ));
            previews
                .run(Priority::Interactive, Weight::Heavy, |job| {
                    let result = qrp_qql::account::run(view, settings, &account, &scratch);
                    features::log_job(
                        "qql_run",
                        started,
                        result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                        job,
                    );
                    result
                })
                .map(|result| (account.id, account.canonical, result, Value::Null))
        })
    } else if query["kind"] == "fx_bars" {
        qrp_qql::fx::compile(query).and_then(|bars| {
            previews
                .run(Priority::Interactive, Weight::Heavy, |job| {
                    let result = qrp_qql::fx::run(view, &bars);
                    features::log_job(
                        "qql_run",
                        started,
                        result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                        job,
                    );
                    result
                })
                .map(|result| (bars.id, bars.canonical, result, Value::Null))
        })
    } else if qrp_qql::series::is_series(query) {
        qrp_qql::series::compile(query).and_then(|series| {
            previews
                .run(Priority::Interactive, Weight::Light, |job| {
                    let result = qrp_qql::series::run(view, &series);
                    features::log_job(
                        "qql_run",
                        started,
                        result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                        job,
                    );
                    result
                })
                .map(|result| (series.id, series.canonical, result, Value::Null))
        })
    } else if query["kind"] == "fx_search" {
        qrp_qql::fx_search::compile(query).and_then(|search| {
            previews
                .run(Priority::Interactive, Weight::Heavy, |job| {
                    let result = qrp_qql::fx_search::run(view, &search);
                    features::log_job(
                        "qql_run",
                        started,
                        result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                        job,
                    );
                    result
                })
                .map(|result| (search.id, search.canonical, result, Value::Null))
        })
    } else if query["kind"] == "fx_shapes" {
        qrp_qql::fx_shapes::compile(query).and_then(|shapes| {
            previews
                .run(Priority::Interactive, Weight::Heavy, |job| {
                    // The finished minutes made from the live rates follow the view's own,
                    // as the chart's bars read them (fx_view.rs).
                    let result = crate::fx_view::shapes_result(
                        data_root,
                        view,
                        &shapes,
                        clock::now_millis() as i64,
                    )
                    .0;
                    features::log_job(
                        "qql_run",
                        started,
                        result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                        job,
                    );
                    result
                })
                .map(|result| (shapes.id, shapes.canonical, result, Value::Null))
        })
    } else if query["kind"] == "fx_trial" {
        fx_trial_query(data_root, query).and_then(|trial| {
            previews
                .run(Priority::Interactive, Weight::Heavy, |job| {
                    // The times kept of the highs and lows of the pair's minutes tell a
                    // minute's order where they are (qql.md 2.11, rule 3).
                    let kept = crate::fx_live::KeptTimes::new(data_root, trial.pair());
                    let result =
                        qrp_qql::fx_trial::run_with_times(view, &trial, Some(&|t| kept.at(t)));
                    features::log_job(
                        "qql_run",
                        started,
                        result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                        job,
                    );
                    result
                })
                .map(|result| (trial.id, trial.canonical, result, Value::Null))
        })
    } else if query["kind"] == "fx_trial_pairs" {
        qrp_qql::fx_trial_pairs::compile(query, &|one| fx_trial_query(data_root, one)).and_then(
            |pairs| {
                previews
                    .run(Priority::Interactive, Weight::Heavy, |job| {
                        // One pair after another: the bars of one pair are held at a time.
                        let result = pairs
                            .trials
                            .iter()
                            .map(|trial| {
                                let kept = crate::fx_live::KeptTimes::new(data_root, trial.pair());
                                qrp_qql::fx_trial::run_with_times(
                                    view,
                                    trial,
                                    Some(&|t| kept.at(t)),
                                )
                            })
                            .collect::<Result<Vec<Value>, QqlError>>()
                            .map(|results| qrp_qql::fx_trial_pairs::combine(&results));
                        features::log_job(
                            "qql_run",
                            started,
                            result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                            job,
                        );
                        result
                    })
                    .map(|result| (pairs.id, pairs.canonical, result, Value::Null))
            },
        )
    } else if query["kind"] == "fx_trial_vary" {
        fx_vary_query(data_root, query).and_then(|mut vary| {
            vary.before = Some(if vary_unkept(data_root, &vary) {
                qrp_qql::fx_trial_vary::Before::default()
            } else {
                tried_before(data_root, &vary, before)?
            });
            let listed = Going::begin(&vary);
            vary_rows(
                data_root,
                previews,
                view,
                &vary,
                started,
                &listed.0,
                &mut |_| {},
            )
            .map(|(result, finished)| {
                let (id, canonical) = finished.unwrap_or((vary.id, vary.canonical));
                (id, canonical, result, Value::Null)
            })
        })
    } else if query["kind"] == "instruments" {
        run_instruments(data_root, previews, view, query, started, None)
    } else {
        let library = qrp_feature::Library::load(data_root).map_err(|e| {
            QqlError::new(
                "QQL_INTERNAL",
                format!("保存済みの分析指標を読めません: {e}"),
            )
        })?;
        qrp_qql::compile_with(query, &library, &|strategy| {
            strategies::portfolio_definition(data_root, strategy)
        })
        .and_then(|search| {
            previews
                .run(Priority::Interactive, Weight::Heavy, |job| {
                    let result = qrp_qql::run(view, settings, &search);
                    features::log_job(
                        "qql_run",
                        started,
                        result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                        job,
                    );
                    result
                })
                .map(|output| (search.id, search.canonical, json!(output), Value::Null))
        })
    }
}

/// An `instruments` query checked as the run checks it: `then` is given the query and what
/// checks the query of a stage of `narrow` the same way (the same Strategies and Features).
fn with_instruments<T>(
    data_root: &Path,
    query: &Value,
    then: impl FnOnce(
        qrp_qql::instruments::Instruments,
        &dyn Fn(&Value) -> Result<qrp_qql::instruments::Instruments, QqlError>,
    ) -> Result<T, QqlError>,
) -> Result<T, QqlError> {
    // The columns of a trade list may call saved Features (the library is read only then).
    let library = if query["trade_list"]["columns"].is_object()
        || query["trade_stats"]["columns"].is_object()
    {
        Some(qrp_feature::Library::load(data_root).map_err(|e| {
            QqlError::new(
                "QQL_INTERNAL",
                format!("保存済みの分析指標を読めません: {e}"),
            )
        })?)
    } else {
        None
    };
    let lookup: &dyn qrp_dsl::expand::FeatureLookup = match &library {
        Some(library) => library,
        None => &qrp_dsl::expand::NoFeatures,
    };
    let compile = |query: &Value| {
        qrp_qql::instruments::compile_with(
            query,
            &|strategy| strategies::portfolio_definition(data_root, strategy),
            lookup,
        )
    };
    then(compile(query)?, &compile)
}

/// The run of an `instruments` query as one job; `watch` is told of the points of a
/// `sample` as they go ([`stream_instruments`]).
fn run_instruments(
    data_root: &Path,
    previews: &Previews,
    view: &mut View,
    query: &Value,
    started: Instant,
    watch: Option<&qrp_qql::instruments::Watch<'_>>,
) -> Result<Evaluated, QqlError> {
    with_instruments(data_root, query, |instruments, compile| {
        let scratch = data_root.join("qql").join("scratch").join(format!(
            "{}-{}",
            &instruments.id[..16],
            clock::now_millis()
        ));
        previews
            .run(Priority::Interactive, Weight::Heavy, |job| {
                let result =
                    qrp_qql::instruments::run_watched(view, &instruments, &scratch, compile, watch);
                features::log_job(
                    "qql_run",
                    started,
                    result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                    job,
                );
                result
            })
            .map(|result| (instruments.id, instruments.canonical, result, Value::Null))
    })
}

/// The asset an `fx_trial` that names a Strategy reads when its query writes none: the one the
/// script writes.
fn script_asset(data_root: &Path, query: &Value) -> Option<String> {
    if !query["asset"].is_null() || query["strategy"].is_null() {
        return None;
    }
    let canonical = if query["kind"] == "fx_trial" {
        fx_trial_query(data_root, query).ok()?.canonical
    } else if query["kind"] == "fx_trial_vary" {
        fx_vary_query(data_root, query).ok()?.canonical
    } else {
        return None;
    };
    canonical["asset"].as_str().map(str::to_owned)
}

/// The currency pairs a `POST /qql/run` body asks of the bars (`USD_JPY`; the made-up pair
/// and the crypto symbols too, `fx_trial*` and `fx_search`): the query's `asset`, its `assets`, or when it writes none the one the script of the
/// Strategy it names writes. Empty for a query of another kind than the currency rules and
/// for one that names no pair this build knows (the run says what is wrong with it).
pub(crate) fn fx_pairs_asked(data_root: &Path, body: &Value) -> Vec<&'static str> {
    let query = &body["query"];
    if !query["kind"]
        .as_str()
        .is_some_and(|kind| kind.starts_with("fx_trial") || kind == "fx_search")
    {
        return Vec::new();
    }
    let mut assets: Vec<String> = query["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    assets.extend(query["asset"].as_str().map(str::to_owned));
    assets.extend(script_asset(data_root, query));
    let mut pairs: Vec<&'static str> = assets
        .iter()
        .filter_map(|asset| {
            qrp_qql::fx::pair_of(asset)
                .or_else(|| qrp_qql::fx::made_up_pair_of(asset))
                .or_else(|| qrp_qql::fx::crypto_symbol_of(asset))
        })
        .collect();
    pairs.dedup();
    pairs
}

/// Whether an `fx_trial_vary` (compiled) runs on the made-up pair: it is then kept nowhere,
/// and counts nothing tried before (what was tried is of real pairs, kept in the history).
fn varies_made_up(vary: &qrp_qql::fx_trial_vary::FxTrialVary) -> bool {
    vary.canonical["asset"]
        .as_str()
        .is_some_and(|asset| qrp_qql::fx::made_up_pair_of(asset).is_some())
}

/// Whether an `fx_trial_vary` is kept nowhere and counts nothing tried before: on the made-up
/// pair, or while the demo is active (its bars are invented; what was tried is of real bars,
/// kept in the history, and the history must not hold what was tried on the demo's after the
/// switch to real data, 旧Issue 1505 S2).
fn vary_unkept(data_root: &Path, vary: &qrp_qql::fx_trial_vary::FxTrialVary) -> bool {
    varies_made_up(vary) || crate::demo::active(data_root)
}

/// The view of the made-up pair's place (fx_synthetic.rs).
pub(crate) fn made_up_view(data_root: &Path) -> Result<View, Response> {
    qrp_data::DataPlane::new(&crate::fx_synthetic::dir(data_root))
        .open_view()
        .map_err(|_| {
            Response::error(
                409,
                "FX_SYNTHETIC_NOT_READY",
                "架空のペア（DIG/JPY）の足をまだ取り込んでいる途中です。少し待ってやり直してください",
            )
        })
}

/// Whether the body writes an `explain` that asks for anything: `true` (the plan) or a value that
/// is not a boolean (refused further on). `explain: false` and none are the same request, the run
/// itself: the tool of MCP writes `false` beside a query it runs (旧Issue 1900).
pub(crate) fn plan_asked(body: &Value) -> bool {
    !(body["explain"].is_null() || body["explain"] == Value::Bool(false))
}

/// `POST /api/qql/run` `{"query": {...}, "caller"?: "screen"|"ai"|"cli"}`: the result, with
/// the query's canonical form and id, the code tag, the view and the Settings it ran with.
/// Every run, a refused one included, is appended to the history. With `"stream": true` (an
/// `fx_trial_vary`, or an `instruments` with `sample` or `auto`) the answer is NDJSON: see
/// [`stream_vary`] and [`stream_instruments`].
fn run(data_root: &Path, previews: &Arc<Previews>, body: &Value) -> Answer {
    let started = Instant::now();
    // The plan of a query (`explain`) writes nothing (no job, no line in the history), so it
    // is answered while the demo is active too: a writer of a query can check it there.
    // And a trial of the currency rules (`fx_trial`) is run there over the demo's bars and
    // answered without being kept: no line in the history, no row in the ledger of tries,
    // no result page ([`unkept`]).
    let demo = crate::demo::active(data_root);
    let tried_unkept = body["query"]["kind"] == "fx_trial" && body["stream"] != Value::Bool(true);
    // A trial over the made-up pair (fx_synthetic.rs) is run over the bars of its place and
    // kept nowhere either, and so is a sweep of its values (`fx_trial_vary` on it alone, Issue
    // 旧番号 1811; the public demo does not pass that query, public_demo.rs). No other query names
    // it: its bars are in no other view.
    // The pair is the query's, or when it writes none, the one the script of the Strategy it
    // names writes (旧Issue 1557: it was read from the home's own bars, which have none of it).
    let made_up = body["query"]["asset"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| script_asset(data_root, &body["query"]))
        .is_some_and(|asset| qrp_qql::fx::made_up_pair_of(&asset).is_some());
    let varied = body["query"]["kind"] == "fx_trial_vary";
    let among_pairs = body["query"]["assets"].as_array().is_some_and(|assets| {
        assets
            .iter()
            .filter_map(Value::as_str)
            .any(|asset| qrp_qql::fx::made_up_pair_of(asset).is_some())
    });
    if among_pairs {
        return Err(Response::error(
            400,
            "QQL_INVALID_QUERY",
            "架空のペア（DIG/JPY）は、ほかのペアとまとめて値を振れません。asset に1つだけ書きます",
        ));
    }
    let planned = plan_asked(body);
    if made_up && !((tried_unkept || varied) && !planned) {
        return Err(Response::error(
            400,
            "QQL_INVALID_QUERY",
            "架空のペア（DIG/JPY、synth.fx.xtsjpy.m1）は為替の試算（fx_trial、stream なし）と値を振る試算（fx_trial_vary）だけが読めます（explain は付けられません）。作った値なので、記録は残りません",
        ));
    }
    if made_up && !crate::fx_synthetic::active(data_root) {
        return Err(Response::error(
            409,
            "FX_SYNTHETIC_OFF",
            "架空のペア（DIG/JPY）は入っていません。為替の画面で入れると試算できます",
        ));
    }
    // A sweep of the currency rules runs on the demo's bars too, kept nowhere as its trial
    // (旧Issue 1505 S2: with no key, the way stopped before 値を振る). The public demo does not
    // pass it (public_demo.rs).
    let varied_unkept = body["query"]["kind"] == "fx_trial_vary" && !planned;
    if demo && body["explain"] != Value::Bool(true) && !tried_unkept && !varied_unkept {
        return Err(Response::error(
            409,
            "DEMO_ACTIVE",
            "合成データの間は QQL を実行できません（記録が実データに切り替えた後も残るため）。為替の試算（fx_trial）と値を振る試算（fx_trial_vary）だけは合成の足で流せます（記録は残りません）。書き方の確かめは、query の中ではなく要求の上の段（qql_run の引数 explain、HTTP は本文の explain）に true を付けて流せます（search と portfolio）。データ設定で実データを取得するか、「今ある分で実データに切り替える」で切り替えると実行できます",
        ));
    }
    let caller = match &body["caller"] {
        Value::Null => "screen",
        Value::String(c) if CALLERS.contains(&c.as_str()) => c.as_str(),
        _ => {
            return Err(Response::error(
                400,
                "QQL_INVALID_QUERY",
                "caller は screen、ai、cli のどれかです",
            ));
        }
    };
    let settings = features::run_settings(data_root)?;
    let mut view = if made_up {
        made_up_view(data_root)?
    } else {
        features::open_view(data_root)?
    };
    match &body["explain"] {
        Value::Null | Value::Bool(false) => {}
        Value::Bool(true) => return explain(data_root, &view, settings.as_ref(), &body["query"]),
        _ => {
            return Err(Response::error(
                400,
                "QQL_INVALID_QUERY",
                "explain は真偽値です",
            ));
        }
    }
    match &body["stream"] {
        Value::Null | Value::Bool(false) => {}
        Value::Bool(true) if body["query"]["kind"] == "fx_trial_vary" => {
            // A query that is refused is answered (and kept in the history) as without `stream`.
            // (So is one whose history cannot be read for what was tried before.)
            if let Ok(mut vary) = fx_vary_query(data_root, &body["query"])
                && let Ok(tried) = if vary_unkept(data_root, &vary) {
                    Ok(qrp_qql::fx_trial_vary::Before::default())
                } else {
                    tried_before(data_root, &vary, None)
                }
            {
                vary.before = Some(tried);
                drop(view);
                return Ok(stream_vary(
                    data_root, previews, body, caller, vary, started,
                ));
            }
        }
        Value::Bool(true)
            if body["query"]["kind"] == "instruments"
                && (body["query"]["sample"].is_object() || body["query"]["auto"].is_object()) =>
        {
            // A query that is refused is answered (and kept in the history) as without `stream`.
            let points = with_instruments(data_root, &body["query"], |instruments, _| {
                Ok(instruments.sample_points())
            });
            if let Ok(Some(points)) = points {
                drop(view);
                return Ok(stream_instruments(
                    data_root, previews, body, caller, points, started,
                ));
            }
        }
        _ => {
            return Err(Response::error(
                400,
                "QQL_INVALID_QUERY",
                "stream は真偽値で、fx_trial_vary と、sample か auto のある instruments だけが取ります",
            ));
        }
    }
    let ran = Ran::of(data_root, &view, settings.as_ref())?;
    let outcome = evaluate(
        data_root,
        previews,
        &mut view,
        settings.as_ref(),
        &body["query"],
        None,
        started,
    );
    if demo || made_up {
        let note = if made_up {
            UNKEPT_MADE_UP_NOTE
        } else {
            UNKEPT_NOTE
        };
        return unkept(ran, outcome, started, note, &view)
            .map(|answer| Response::json(200, &answer));
    }
    record(data_root, body, caller, &view, ran, outcome, started)
        .map(|answer| Response::json(200, &answer))
}

/// What a run on the demo's data says of itself (`demo` of its answer).
pub(crate) const UNKEPT_NOTE: &str = "合成データ（作った値で、実在の相場ではありません）での試算です。成績として扱えません。この試算は記録に残らず（履歴・試した数・結果のページに入りません）、実データに切り替えると読めなくなります";

/// What a trial over the made-up pair says of itself (`demo` of its answer).
pub(crate) const UNKEPT_MADE_UP_NOTE: &str = "架空のペア DIG/JPY（作った値で、実在の相場ではありません）での試算です。成績として扱えません。この試算は記録に残りません（履歴・試した数・結果のページに入りません）";

/// The answer of a run while the demo is active, or of a trial over the made-up pair: the
/// result as [`record`] answers it, kept nowhere (nothing is written, nothing is held for a
/// result page), so it names no run and no page, and says what it was run on (`demo`, with
/// `note`).
fn unkept(
    ran: Ran,
    outcome: Result<Evaluated, QqlError>,
    started: Instant,
    note: &str,
    view: &View,
) -> Result<Value, Response> {
    let (id, canonical, mut answer, _) =
        outcome.map_err(|error| Response::error(status(error.code), error.code, &error.message))?;
    let digest = core_digest(&answer);
    let map = answer.as_object_mut().expect("an object");
    map.insert("query_id".into(), json!(id));
    if let Some(stored) = fx_stored_bars(view, &canonical) {
        map.insert("fx_data".into(), stored);
    }
    add_integer_cross(map);
    map.insert("query".into(), canonical);
    map.insert("code".into(), json!(ran.code));
    map.insert("view".into(), ran.view_json);
    map.insert("settings".into(), ran.settings_json);
    map.insert("result_digest".into(), json!(digest));
    // Of a run kept nowhere the digest is the core already.
    map.insert("result_digest_core".into(), json!(digest));
    map.insert(
        "elapsed_ms".into(),
        json!(started.elapsed().as_millis() as u64),
    );
    map.insert(
        "demo".into(),
        json!({"synthetic": true, "kept": false, "note": note}),
    );
    Ok(answer)
}

/// The fields of an answer that say how much data was read, not what the question answered:
/// the bars read before and after the period (`bars_evaluated`) and what the place held
/// (`held`, `held_mb`, `held_limit_mb`).
const EXTENT_KEYS: [&str; 4] = ["bars_evaluated", "held", "held_mb", "held_limit_mb"];

/// `answer` without [`EXTENT_KEYS`] (see [`core_digest`]). Why a run kept nowhere has no stored digest to keep still: a made-up
/// pair's place keeps taking in bars while it runs, and where the first bar of its history
/// falls on a clock of five minutes depends on the minute it was started in, so the bars read
/// outside the period (and with them the digest) differ between two starts and grow with the
/// minutes, though the trades and every figure of the period are the same. Nothing is kept of
/// such a run, so there is no stored digest to keep still, which is why the kept runs keep
/// theirs as they are (their digests are compared with the history, qql.md 7).
fn without_extent(answer: &Value) -> Value {
    let mut answer = answer.clone();
    if let Some(map) = answer.as_object_mut() {
        for key in EXTENT_KEYS {
            map.remove(key);
        }
    }
    answer
}

/// The digest of what the period answered, with [`EXTENT_KEYS`] left out: `result_digest_core`
/// of an answer. The one place the keys left out are named, for the run kept nowhere (whose
/// `result_digest` is this) and for the kept one (whose `result_digest` is of the whole answer,
/// as stored in the history, and is not changed: the core is given beside it, never stored).
fn core_digest(result: &Value) -> String {
    qrp_qql::digest(&without_extent(result))
}

/// `integer_cross` of an answer that has [`EXTENT_KEYS`] (a trial, a sweep, a search): how many times the
/// integer road of a cross of two means (`qrp_dsl::use_integer_cross`, docs/spec/dsl.md §9) was taken and
/// the times it gave way to the evaluator, by reason, **since the process began** (the runs beside this
/// one are in it: count by the difference of two answers). Added to the answer after the digest is
/// made, like `fx_data`: no digest, query id or result changes, and the history has none.
fn add_integer_cross(answer: &mut Map<String, Value>) {
    if !EXTENT_KEYS.iter().any(|key| answer.contains_key(*key)) {
        return;
    }
    let stats = qrp_dsl::cross_stats();
    answer.insert(
        "integer_cross".into(),
        json!({
            "since_start": true,
            "taken": stats.taken, "cells": stats.cells,
            "other_form": stats.other_form, "off_grid": stats.off_grid, "window": stats.window,
            "too_large": stats.too_large, "short": stats.short,
        }),
    );
}

/// Where the bars the Data Plane holds of the pair of an `fx_trial`, `fx_trial_vary` or
/// `fx_search` end, beside the end of its period (`fx_data` of the answer, 旧Issue 1858): the
/// last 1-minute bar whose minute begins in the period, and the end of the period (`to`),
/// both UTC. A last bar well before the period's end says the bars are not all there (the
/// history of a pair is still being taken in, or its source stopped); a trial is answered as
/// it is. Added to the answer after the digest is made: no digest, query id or result
/// changes, and a stored result has none. A period with no bar at all adds a `note` saying
/// so. An `fx_trial_pairs` (several pairs) has `fx_data` as `{"pairs": [one such row per
/// pair]}`, with the `note` when a pair has no bar. None for another kind of query and a
/// period that cannot be read.
fn fx_stored_bars(view: &View, query: &Value) -> Option<Value> {
    let kind = query["kind"].as_str()?;
    if !matches!(
        kind,
        "fx_trial" | "fx_trial_vary" | "fx_search" | "fx_trial_pairs"
    ) {
        return None;
    }
    // The canonical form writes the period as instants (`2024-03-20T00:00+09:00`): it ends
    // before `to`.
    let begin = qrp_qql::fx::instant(query["from"].as_str()?)?;
    let end = qrp_qql::fx::instant(query["to"].as_str()?)?;
    let row = |asset: &str| -> Option<Value> {
        let pair = qrp_qql::fx::pair_of(asset).or_else(|| qrp_qql::fx::made_up_pair_of(asset))?;
        let last = last_stored_bar(view, pair, begin, end);
        let utc =
            |micros: i64| qrp_provider::time::format_rfc3339_utc(micros.div_euclid(1_000_000));
        Some(json!({
            "pair": pair,
            "last_stored_bar": last.map(utc),
            "period_end": utc(end),
        }))
    };
    let missing = |row: &Value| {
        // A trial over no bars has no trade, which reads as a rule that never enters (a
        // run of AIs in 12-27 took it for one): the answer says the bars are what is missing.
        // A search has no trade: its rows (or counts) are what read as 0.
        let zero = if kind == "fx_search" {
            "行や件数が0なのは式や条件のためではなく"
        } else {
            "取引が0件なのは規則のためではなく"
        };
        let zero_en = if kind == "fx_search" {
            "the 0 rows or counts come from the missing bars, not from the expression or the condition"
        } else {
            "the 0 trades come from the missing bars, not from the rule"
        };
        let pair = row["pair"].as_str().unwrap_or("");
        format!(
            "{pair} の足が、この期間には1本も入っていません(Data Plane に無い)。{zero}、足が無いためです。取り込み設定(fx-follow)と、足のある期間を確かめてください / No 1-minute bar of {pair} lies in this period (the Data Plane holds none there): {zero_en}. Check the fetch settings (fx-follow) and the days the bars cover (the pairs' first_day and last_day: strategy_list `fx_pairs`; with the synthetic demo, qql_examples places its currency examples on them)."
        )
    };
    if kind == "fx_trial_pairs" {
        let rows: Vec<Value> = query["assets"]
            .as_array()?
            .iter()
            .filter_map(|asset| row(asset.as_str()?))
            .collect();
        let mut stored = json!({"pairs": rows});
        let empty: Vec<&str> = stored["pairs"]
            .as_array()?
            .iter()
            .filter(|row| row["last_stored_bar"].is_null())
            .filter_map(|row| row["pair"].as_str())
            .collect();
        if !empty.is_empty() {
            let note = format!(
                "{} の足が、この期間には1本も入っていません(Data Plane に無い)。その通貨ペアの取引が0件なのは規則のためではなく、足が無いためです。取り込み設定(fx-follow)と、足のある期間を確かめてください / No 1-minute bar of {} lies in this period (the Data Plane holds none there): a pair's 0 trades come from the missing bars, not from the rule. Check the fetch settings (fx-follow) and the days the bars cover (strategy_list `fx_pairs`).",
                empty.join("・"),
                empty.join(", ")
            );
            stored["note"] = json!(note);
        }
        return Some(stored);
    }
    let mut stored = row(query["asset"].as_str()?)?;
    if stored["last_stored_bar"].is_null() {
        stored["note"] = json!(missing(&stored));
    }
    Some(stored)
}

/// The last 1-minute bar of `pair` whose minute begins in `begin..end` (microseconds), if any.
fn last_stored_bar(view: &View, pair: &str, begin: i64, end: i64) -> Option<i64> {
    const DAY: i64 = 86_400 * 1_000_000;
    // From the end backwards, a week at a time: the last bar is nearly always in the first.
    let mut last = None;
    let mut high = end;
    while high > begin && last.is_none() {
        let low = (high - 7 * DAY).max(begin);
        last = view
            .fx_bars_m1(pair, low, high)
            .iter()
            .filter_map(|chunk| {
                qrp_data::FxBarColumns::new(chunk)
                    .open_times
                    .last()
                    .copied()
            })
            .max();
        high = low;
    }
    last
}

/// What a run is kept with besides its query: the code, the view, the Settings, and the
/// fingerprint of the saved Features.
struct Ran {
    code: String,
    view_json: Value,
    settings_json: Value,
    features: String,
}

impl Ran {
    fn of(
        data_root: &Path,
        view: &View,
        settings: Option<&qrp_dsl::Settings>,
    ) -> Result<Ran, Response> {
        let code = qrp_dsl::derived::code_tag().to_owned();
        let view_json = json!({
            "number": view.number(),
            "lineage": view.lineage(),
            "format": view.format(),
        });
        let settings_json = settings.map_or(Value::Null, |s| {
            json!({
                "target_gross_budget_jpy": s.target_gross_budget_jpy,
                "minimum_purchasable_lots": s.minimum_purchasable_lots,
            })
        });
        Ok(Ran {
            code,
            view_json,
            settings_json,
            features: features_tag(data_root)?,
        })
    }
}

/// Appends a run to the history and, when it succeeded, keeps it for its result page: the
/// answer of `POST /api/qql/run`, or its refusal.
fn record(
    data_root: &Path,
    body: &Value,
    caller: &str,
    view: &View,
    ran: Ran,
    outcome: Result<Evaluated, QqlError>,
    started: Instant,
) -> Result<Value, Response> {
    let Ran {
        code,
        view_json,
        settings_json,
        features,
    } = ran;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let (query_id, run_id, query, result, digest, outcome_code) = match &outcome {
        Ok((id, canonical, result, _)) => {
            let digest = qrp_qql::digest(result);
            let millis = unique_millis();
            (
                Some(id.clone()),
                Some(qrp_qql::run_id(id, millis, &digest)),
                canonical.clone(),
                result.clone(),
                Some(digest),
                "OK",
            )
        }
        Err(error) => (
            None,
            None,
            body["query"].clone(),
            json!({"code": error.code, "message": error.message}),
            None,
            error.code,
        ),
    };
    // What the Strategy read of the series providers declared, as this view held it.
    let data_series = crate::data_series::of_query(view, &query);
    let entry = Entry {
        at: clock::now_utc(),
        caller: caller.to_owned(),
        query_id: query_id.clone(),
        run_id: run_id.clone(),
        query: query.clone(),
        code: code.clone(),
        view: view_json.clone(),
        settings: settings_json.clone(),
        named: names_a_saved_version(&body["query"]),
        sharpes: sharpes_of(&result),
        data_series: data_series.clone(),
        outcome: outcome_code.to_owned(),
        elapsed_ms,
        result_digest: digest.clone(),
        result: outcome.is_err().then(|| result.clone()),
    };
    // The ledger of tries is what the counts read (qql.md §5): a run whose row cannot be
    // appended is not answered, so that no try goes uncounted. The ledger is made from the
    // history first where that is still to do, before this run's line is written to either.
    let failed = |what: &str, error: std::io::Error| {
        features::internal(crate::error::Error::Op(format!("{what}: {error}")))
    };
    // A ledger that cannot be made now (a history that cannot be read) is made later, from
    // the history this run's line is written to: the run is answered, and the counts refuse
    // until then.
    let ledger = tried_ledger_of(data_root).ok();
    History::new(data_root)
        .append(&entry)
        .map_err(|e| failed("append the QQL history", e))?;
    let line = serde_json::to_value(&entry).expect("an entry is JSON");
    let keys = |query: &Value, settings: &Value| trial_keys(data_root, query, settings);
    if let (Some(ledger), Some(row)) = (ledger, qrp_qql::tried::row(&line, &keys, None)) {
        ledger
            .append(&row)
            .map_err(|e| failed("append the ledger of tries", e))?;
    }
    match outcome {
        Ok((id, _, _, series)) => {
            let run_id = run_id.expect("a successful run has an id");
            let page = format!("/qql/{id}");
            let run_page = format!("/qql/run/{run_id}");
            let saved = saved_json(&SavedRun {
                at: &entry.at,
                caller,
                query_id: &id,
                run_id: &run_id,
                query: &query,
                code: &code,
                view: &view_json,
                settings: &settings_json,
                elapsed_ms,
                digest: digest.as_deref().unwrap_or_default(),
                result: &result,
                series: &series,
                data_series: data_series.clone(),
                data_last_day: data_last_day(view),
                history: None,
            });
            cache_put(live_key(&run_id, &code, &view_json, &features), saved);
            // The digest of what the period answered, beside the whole answer's (which is the
            // history's and is not changed): two builds that read a different amount of data
            // for the same trades have the same core.
            let core = core_digest(&result);
            // Everything is computed and in the digest; what is answered is what is asked for.
            let mut answer = if body["query"]["kind"] == "portfolio" {
                qrp_qql::portfolio::selected(&result, &body["query"]["select"])
            } else {
                result
            };
            if body["query"]["kind"] == "instruments" && answer["trade_list"].is_object() {
                strategies::name_trade_list_terms(
                    data_root,
                    &body["query"]["strategy"],
                    &mut answer["trade_list"],
                );
            }
            let map = answer.as_object_mut().expect("an object");
            map.insert("query_id".into(), json!(query_id));
            map.insert("run_id".into(), json!(run_id));
            let stored = fx_stored_bars(view, &query);
            map.insert("query".into(), query);
            map.insert("code".into(), json!(code));
            map.insert("view".into(), view_json);
            map.insert("settings".into(), settings_json);
            if let Some(series) = data_series {
                map.insert("data_series".into(), series);
            }
            if let Some(stored) = stored {
                map.insert("fx_data".into(), stored);
            }
            add_integer_cross(map);
            map.insert("result_digest".into(), json!(digest));
            map.insert("result_digest_core".into(), json!(core));
            map.insert("elapsed_ms".into(), json!(elapsed_ms));
            map.insert("page".into(), json!(page));
            map.insert("run_page".into(), json!(run_page));
            Ok(answer)
        }
        Err(error) => Err(Response::error(
            status(error.code),
            error.code,
            &error.message,
        )),
    }
}

/// The runs of an `fx_trial_vary`, one after another as one job: its result. `each` is called
/// after every run with the rows so far. When the sweep was finished early ([`finish`]), the
/// result is that of the query with the stages done, given beside it (its id and its
/// canonical form).
fn vary_rows(
    data_root: &Path,
    previews: &Previews,
    view: &View,
    vary: &qrp_qql::fx_trial_vary::FxTrialVary,
    started: Instant,
    going: &Going,
    each: &mut dyn FnMut(&qrp_qql::fx_trial_vary::Rows),
) -> Result<(Value, Option<(String, Value)>), QqlError> {
    previews
        // A sweep: behind what someone waits for on the screen, and behind the
        // live judgements (runtime.md 3.1).
        .run(Priority::Batch, Weight::Heavy, |job| {
            // Where the time goes, for the log: before the job began (reading the query, the
            // history and the wait for a room), in the trials, and in making the runs of the
            // later stages and pairs.
            let before_job = started.elapsed();
            let (in_trials, in_making) = (
                std::cell::Cell::new(Duration::ZERO),
                std::cell::Cell::new(Duration::ZERO),
            );
            let making = |began: Instant| in_making.set(in_making.get() + began.elapsed());
            // The runs read the same bars, read once; of a run only its row is held.
            let mut rows = qrp_qql::fx_trial_vary::Rows::default();
            // The runs of a stage on one asset: `add` is given each run's place and result.
            let on = |runs: &[qrp_qql::fx_trial_vary::Run],
                      add: &mut dyn FnMut(usize, Value)|
             -> Result<(), QqlError> {
                let Some((_, first)) = runs.first() else {
                    return Ok(());
                };
                let kept = crate::fx_live::KeptTimes::new(data_root, first.pair());
                let trials: Vec<&qrp_qql::fx_trial::FxTrial> =
                    runs.iter().map(|(_, trial)| trial).collect();
                let mut at = 0;
                let began = Instant::now();
                // The runs are previews: their long windows are summed as running totals,
                // far faster and not the same last digits (qql.md 2.11c). A run picked from
                // them is worked out again as an `fx_trial` of its own.
                let done = qrp_dsl::with_running_sums(true, || {
                    qrp_qql::fx_trial::briefs(
                        view,
                        &trials,
                        vary.max_runs,
                        vary.by_day(),
                        Some(&|t| kept.at(t)),
                        Some(&going.stop),
                        &mut |one| {
                            add(at, one);
                            at += 1;
                        },
                    )
                });
                in_trials.set(in_trials.get() + began.elapsed());
                done
            };
            // The grid, then the stages of `refine`: each made from the rows before it.
            // The trials of a stage are made a block of its runs at a time on each asset (the
            // runs are the same however they are cut), run and dropped: the trials held are a
            // block's, not every run's.
            let stage =
                |rows: &mut qrp_qql::fx_trial_vary::Rows,
                 points: &[Vec<Value>],
                 each: &mut dyn FnMut(&qrp_qql::fx_trial_vary::Rows)| {
                    if vary.assets.is_empty() {
                        for here in points.chunks(BLOCK) {
                            let began = Instant::now();
                            let there = vary.block(0, here)?;
                            making(began);
                            on(&there, &mut |at, one| {
                                rows.add(vary, &here[at], &one);
                                going.done.store(rows.len(), Ordering::Relaxed);
                                each(rows);
                            })?;
                        }
                        return Ok(());
                    }
                    // With `assets`: the stage on one asset after another (the bars of one
                    // are held at a time), and its rows when the last is done. Each run
                    // tried is counted and told (`each` with no new row), so the sweep shows
                    // it moves before its rows come.
                    let mut tried = |rows: &mut qrp_qql::fx_trial_vary::Rows, at, one: Value| {
                        rows.add_on(vary, at, &one);
                        going.tried.fetch_add(1, Ordering::Relaxed);
                        each(rows);
                    };
                    for asset in 0..vary.assets.len() {
                        if asset > 0 && going.stop.load(Ordering::Relaxed) {
                            // Asked to stop: the next pair's bars are not read (as `briefs` does).
                            return Err(QqlError::new(
                                "QQL_CANCELLED",
                                "途中で止めました（止める指示があったので、残りの通りは流していません）",
                            ));
                        }
                        for (block, here) in points.chunks(BLOCK).enumerate() {
                            let began = Instant::now();
                            let there = vary.block(asset, here)?;
                            making(began);
                            let first = block * BLOCK;
                            on(&there, &mut |at, one| tried(rows, first + at, one))?;
                        }
                    }
                    rows.close(vary, points);
                    going.done.store(rows.len(), Ordering::Relaxed);
                    each(rows);
                    Ok(())
                };
            // The stages done when the sweep was asked to add no more.
            let finished = std::cell::Cell::new(None);
            let result = (|| -> Result<(), QqlError> {
                stage(&mut rows, &vary.points, each)?;
                for done in 0..vary.stages() {
                    if going.finish.load(Ordering::Relaxed) {
                        finished.set(Some(done));
                        break;
                    }
                    let began = Instant::now();
                    let more = rows.refine(vary)?;
                    making(began);
                    if more.is_empty() {
                        break;
                    }
                    // The stage is told before its first row.
                    each(&rows);
                    stage(&mut rows, &more, each)?;
                }
                // `hold`: the places found, once on the stretch kept from the search.
                let began = Instant::now();
                let held = rows.hold(vary)?;
                making(began);
                if held.is_empty() {
                    return Ok(());
                }
                let searched = rows.len();
                if vary.assets.is_empty() {
                    for here in held.chunks(BLOCK) {
                        let began = Instant::now();
                        let there = vary.block_held(0, here)?;
                        making(began);
                        on(&there, &mut |at, one| {
                            rows.add_held(vary, &here[at], &one);
                            going
                                .done
                                .store(searched + rows.held_len(), Ordering::Relaxed);
                        })?;
                    }
                    return Ok(());
                }
                for asset in 0..vary.assets.len() {
                    for (block, here) in held.chunks(BLOCK).enumerate() {
                        let began = Instant::now();
                        let there = vary.block_held(asset, here)?;
                        making(began);
                        let first = block * BLOCK;
                        on(&there, &mut |at, one| rows.add_held_on(vary, first + at, &one))?;
                    }
                }
                rows.close_held(vary, &held);
                Ok(())
            })();
            let ran = rows.len();
            let began = Instant::now();
            // Finished early: the answer of the same query with the stages done.
            let result = result.and_then(|()| match finished.get() {
                None => Ok((rows.answer(vary)?, None)),
                Some(done) => {
                    let mut query = vary.canonical.clone();
                    query["narrow"]["stages"] = json!(done);
                    let mut as_done = qrp_qql::fx_trial_vary::compile(&query)?;
                    as_done.before = vary.before.clone();
                    as_done.auto = vary.auto.clone();
                    let answer = rows.answer(&as_done)?;
                    Ok((answer, Some((as_done.id, as_done.canonical))))
                }
            });
            let answering = began.elapsed();
            let spent = |mut said: Value| {
                said["before_job_ms"] = json!(before_job.as_millis() as u64);
                said["trials_ms"] = json!(in_trials.get().as_millis() as u64);
                said["making_ms"] = json!(in_making.get().as_millis() as u64);
                said["answer_ms"] = json!(answering.as_millis() as u64);
                said
            };
            // One line of the currency log (docs/spec/qql.md §2.9c): counts, names and times.
            crate::fx_view::fx_log(
                data_root,
                features::job_line(
                    "fx_trial_vary",
                    started,
                    result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                    job,
                    spent(if vary.assets.is_empty() {
                        json!({"pair": vary.first.pair(), "frame": vary.first.frame(),
                            "runs": ran})
                    } else {
                        json!({"pairs": vary.assets.len(), "frame": vary.first.frame(),
                            "runs": ran})
                    }),
                ),
            );
            result
        })
}

/// The least time between two `rows` lines of [`stream_vary`].
const STREAM_EVERY: Duration = Duration::from_millis(100);

/// `POST /api/qql/run` with `"stream": true` for an `fx_trial_vary` that compiled
/// (docs/spec/qql.md §2.11c): NDJSON lines while the runs go.
///
/// - `{"type":"start","total_runs","columns"}` at once (the job may wait behind others after it);
/// - `{"type":"rows","done","rows"}`: the rows of the runs finished since the last line, in
///   the order of the result, at most one line each [`STREAM_EVERY`];
/// - `{"type":"done","result"}`: the answer of the run without `stream`, the same in every
///   field; or `{"type":"error","error":{"code","message"}}`.
///
/// The run is kept in the history as without `stream` (one on the made-up pair is kept nowhere, as its
/// trial: [`unkept`]). When the reader goes away the runs
/// not begun yet are not run (the history keeps `QQL_CANCELLED`), as when
/// `POST /api/qql/jobs/<job>/cancel` asks for it; the `start` line names the `job`.
fn stream_vary(
    data_root: &Path,
    previews: &Arc<Previews>,
    body: &Value,
    caller: &str,
    vary: qrp_qql::fx_trial_vary::FxTrialVary,
    started: Instant,
) -> Response {
    let (data_root, previews, body) = (data_root.to_owned(), Arc::clone(previews), body.clone());
    let caller = caller.to_owned();
    Response::ndjson(Box::new(move |out: &mut dyn Write| {
        // A line that cannot be written means the reader went away: no more is written.
        let listed = Going::begin(&vary);
        let going = &listed.0;
        let mut gone = false;
        let mut line = |value: Value| {
            gone = gone
                || out
                    .write_all(format!("{value}\n").as_bytes())
                    .and_then(|()| out.flush())
                    .is_err();
            if gone {
                // Nobody reads the rest: the runs not begun yet are not run.
                going.stop.store(true, Ordering::Relaxed);
            }
        };
        let mut start = json!({
            "type": "start",
            "job": going.job,
            "total_runs": vary.points.len(),
            "columns": qrp_qql::fx_trial_vary::Rows::columns(&vary),
        });
        if vary.staged() {
            // With `refine` or `narrow` the first runs are `total_runs`, and no more than
            // these follow.
            start["max_runs"] = json!(vary.max_runs);
        }
        line(start);
        let answer = (|| {
            let settings = features::run_settings(&data_root)?;
            // The made-up pair's sweep reads its place, and is kept nowhere (as its trial).
            let made_up = varies_made_up(&vary);
            let kept_nowhere = vary_unkept(&data_root, &vary);
            let view = if made_up {
                made_up_view(&data_root)?
            } else {
                features::open_view(&data_root)?
            };
            let ran = Ran::of(&data_root, &view, settings.as_ref())?;
            let (mut sent, mut last, mut stages) = (0, Instant::now(), 0);
            let result = vary_rows(
                &data_root,
                &previews,
                &view,
                &vary,
                started,
                going,
                &mut |rows| {
                    if let Some(begun) = rows.stages().get(stages) {
                        // A stage of `refine` begins: the rows before it first, then its line.
                        if rows.len() > sent {
                            line(
                                json!({"type": "rows", "done": rows.len(), "rows": rows.since(sent)}),
                            );
                            (sent, last) = (rows.len(), Instant::now());
                        }
                        let mut told = begun.clone();
                        told["type"] = json!("stage");
                        line(told);
                        stages += 1;
                    }
                    if last.elapsed() >= STREAM_EVERY && rows.len() > sent {
                        line(json!({"type": "rows", "done": rows.len(), "rows": rows.since(sent)}));
                        (sent, last) = (rows.len(), Instant::now());
                    } else if last.elapsed() >= STREAM_EVERY && !vary.assets.is_empty() {
                        // Several pairs: the runs tried on any pair so far, while no row is
                        // whole yet.
                        let tried = going.tried.load(Ordering::Relaxed);
                        line(json!({"type": "tried", "tried": tried, "pairs": vary.assets.len()}));
                        last = Instant::now();
                    }
                },
            );
            let outcome = result.map(|(result, finished)| {
                let rest = &result["runs"]["rows"].as_array().expect("the rows")[sent..];
                if !rest.is_empty() {
                    line(json!({"type": "rows", "done": sent + rest.len(), "rows": rest}));
                }
                if let Some((_, query)) = &finished {
                    // No more stages were added: said before the answer.
                    line(json!({"type": "finished", "stages": query["narrow"]["stages"]}));
                }
                let (id, canonical) =
                    finished.unwrap_or_else(|| (vary.id.clone(), vary.canonical.clone()));
                (id, canonical, result, Value::Null)
            });
            if kept_nowhere {
                let note = if made_up {
                    UNKEPT_MADE_UP_NOTE
                } else {
                    UNKEPT_NOTE
                };
                return unkept(ran, outcome, started, note, &view);
            }
            record(&data_root, &body, &caller, &view, ran, outcome, started)
        })();
        line(match answer {
            Ok(result) => json!({"type": "done", "result": result}),
            Err(refusal) => {
                let said: Value = serde_json::from_slice(&refusal.body).unwrap_or_default();
                json!({"type": "error", "error": said["error"]})
            }
        });
    }))
}

/// `POST /api/qql/run` with `"stream": true` for an `instruments` with `sample` (or `auto`)
/// that compiled (docs/spec/qql.md §2.8): NDJSON lines while the points go. `points`: the
/// sample's own points and the most the query may run with its stages of `narrow`.
///
/// - `{"type":"start","job","total_runs","max_runs"}` at once (the job may wait behind
///   others after it);
/// - `{"type":"stage","stage","points","planned_runs","instruments","sessions",
///   "evaluations"}` when the points of a stage begin (stage 0: the sample's own):
///   `evaluations` is points × instruments × sessions, what the stage evaluates the Strategy
///   over; `planned_runs` the points done, these, and the most the later stages may add;
/// - `{"type":"point","done","planned_runs","running_ms","remaining_ms","point"}` as each
///   point ends, in the order they end: `running_ms` since the first stage began,
///   `remaining_ms` that time over the points done times the points left of `planned_runs`
///   (an estimate from the pace so far; with stages to come it is of the most they may add);
/// - `{"type":"done","result"}`: the answer of the run without `stream`, the same in every
///   field; or `{"type":"error","error":{"code","message"}}`.
///
/// The run is kept in the history as without `stream`. When the reader goes away, or
/// `POST /api/qql/jobs/<job>/cancel` asks for it, the points not begun yet are not run and
/// the run is `QQL_CANCELLED`.
fn stream_instruments(
    data_root: &Path,
    previews: &Arc<Previews>,
    body: &Value,
    caller: &str,
    (total, most): (usize, usize),
    started: Instant,
) -> Response {
    let (data_root, previews, body) = (data_root.to_owned(), Arc::clone(previews), body.clone());
    let caller = caller.to_owned();
    Response::ndjson(Box::new(move |out: &mut dyn Write| {
        let listed = Going::list("instruments", most, false);
        let going = &listed.0;
        // The points end on the threads of the job: their lines come here to be written.
        let (lines, written) = std::sync::mpsc::channel::<Value>();
        let _ = lines.send(json!({
            "type": "start",
            "job": going.job,
            "total_runs": total,
            "max_runs": most,
        }));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let lines = lines;
                // When the first stage began, the points planned and the points done.
                let pace = Mutex::new((None::<Instant>, most, 0_usize));
                let tell = |told: qrp_qql::instruments::Told<'_>| {
                    let mut pace = pace.lock().unwrap_or_else(|e| e.into_inner());
                    let line = match told {
                        qrp_qql::instruments::Told::Stage {
                            stage,
                            points,
                            before,
                            later,
                            instruments,
                            sessions,
                        } => {
                            pace.0.get_or_insert_with(Instant::now);
                            pace.1 = before + points + later;
                            going.total.store(pace.1, Ordering::Relaxed);
                            json!({
                                "type": "stage",
                                "stage": stage,
                                "points": points,
                                "planned_runs": pace.1,
                                "instruments": instruments,
                                "sessions": sessions,
                                "evaluations": points as u64 * instruments as u64 * sessions as u64,
                            })
                        }
                        qrp_qql::instruments::Told::Point(point) => {
                            pace.2 += 1;
                            going.done.store(pace.2, Ordering::Relaxed);
                            let running = pace.0.map_or(Duration::ZERO, |began| began.elapsed());
                            let left = pace.1.saturating_sub(pace.2);
                            let remaining =
                                running.as_millis() as u64 * left as u64 / pace.2 as u64;
                            json!({
                                "type": "point",
                                "done": pace.2,
                                "planned_runs": pace.1,
                                "running_ms": running.as_millis() as u64,
                                "remaining_ms": remaining,
                                "point": point,
                            })
                        }
                    };
                    let _ = lines.send(line);
                };
                let watch = qrp_qql::instruments::Watch {
                    tell: &tell,
                    stop: &going.stop,
                };
                let answer = (|| {
                    let settings = features::run_settings(&data_root)?;
                    let mut view = features::open_view(&data_root)?;
                    let ran = Ran::of(&data_root, &view, settings.as_ref())?;
                    let outcome = run_instruments(
                        &data_root,
                        &previews,
                        &mut view,
                        &body["query"],
                        started,
                        Some(&watch),
                    );
                    record(&data_root, &body, &caller, &view, ran, outcome, started)
                })();
                let _ = lines.send(match answer {
                    Ok(result) => json!({"type": "done", "result": result}),
                    Err(refusal) => {
                        let said: Value = serde_json::from_slice(&refusal.body).unwrap_or_default();
                        json!({"type": "error", "error": said["error"]})
                    }
                });
            });
            // A line that cannot be written means the reader went away: no more is written,
            // and the points not begun yet are not run.
            let mut gone = false;
            for line in written {
                gone = gone
                    || out
                        .write_all(format!("{line}\n").as_bytes())
                        .and_then(|()| out.flush())
                        .is_err();
                if gone {
                    going.stop.store(true, Ordering::Relaxed);
                }
            }
        });
    }))
}

/// `POST /api/qql/run` with `"explain": true`: the plan of a `portfolio` query, without
/// evaluating it, without a job and without a line in the history.
fn explain(
    data_root: &Path,
    view: &View,
    settings: Option<&qrp_dsl::Settings>,
    query: &Value,
) -> Answer {
    let refused = failure;
    if query["kind"] == "search" {
        return explain_search(data_root, view, settings, query);
    }
    if query["kind"] != "portfolio" {
        return Err(Response::error(
            400,
            "QQL_INVALID_QUERY",
            "explain で読めるのは search と portfolio だけです",
        ));
    }
    let portfolio = qrp_qql::portfolio::compile(query, &|strategy| {
        strategies::portfolio_definition(data_root, strategy)
    })
    .map_err(refused)?;
    require_settings(&portfolio, settings).map_err(refused)?;
    let mut answer = qrp_qql::portfolio::explain(view, settings, &portfolio).map_err(refused)?;
    let map = answer.as_object_mut().expect("an object");
    map.insert("query_id".into(), json!(portfolio.id));
    map.insert("query".into(), portfolio.canonical);
    Ok(Response::json(200, &answer))
}

/// The plan of a `search` (docs/spec/qql.md §2.9): what it would cost, without running it.
fn explain_search(
    data_root: &Path,
    view: &View,
    settings: Option<&qrp_dsl::Settings>,
    query: &Value,
) -> Answer {
    let refused = failure;
    let library = qrp_feature::Library::load(data_root).map_err(|e| {
        Response::error(
            500,
            "QQL_INTERNAL",
            &format!("保存済みの分析指標を読めません: {e}"),
        )
    })?;
    let search = qrp_qql::compile_with(query, &library, &|strategy| {
        strategies::portfolio_definition(data_root, strategy)
    })
    .map_err(refused)?;
    let mut answer = qrp_qql::explain_search(view, settings, &search).map_err(refused)?;
    let map = answer.as_object_mut().expect("an object");
    map.insert("query_id".into(), json!(search.id));
    map.insert("query".into(), search.canonical);
    Ok(Response::json(200, &answer))
}

/// `POST /api/qql/window` `{"run_id" | "query_id", "run": r, "window": w}`: the `w`-th window
/// of the `r`-th run of a saved `portfolio` result, run again as a Preview under the
/// conditions the result was made with (the query's definition, parameters, Settings, cash,
/// costs; the Service's Settings of that run when the query names none). Answers the
/// Preview's `complete` event with its `preview_id` (read the tables with
/// `/api/strategies/preview/details`), `run` and `window` (the `runs` and `rows` indices of
/// the result) and `label` (the run's cash, Settings, limit and grid values). Each window of
/// a result is bit-identical to this Preview, so the Preview's `total_return` is the row's.
/// Writes only a Preview area.
fn window(data_root: &Path, previews: &Previews, body: &Value) -> Answer {
    let started = Instant::now();
    crate::demo::refuse_while_active(data_root, "QQL")?;
    let which = match (body["run_id"].as_str(), body["query_id"].as_str()) {
        (Some(id), None) => Saved::Run(id),
        (None, Some(id)) => Saved::Latest(id),
        _ => {
            return Err(Response::error(
                400,
                "QQL_INVALID_QUERY",
                "run_id か query_id のどちらか1つを渡してください",
            ));
        }
    };
    let index = |name: &str| -> Result<usize, Response> {
        body[name].as_u64().map(|n| n as usize).ok_or_else(|| {
            Response::error(
                400,
                "QQL_INVALID_QUERY",
                &format!("{name} は0からの整数です"),
            )
        })
    };
    let (run_index, window_index) = (index("run")?, index("window")?);
    let saved = history_line(data_root, &which)?;
    if saved["query"]["kind"] != "portfolio" {
        return Err(Response::error(
            400,
            "QQL_INVALID_QUERY",
            "窓の明細を開けるのは portfolio の結果だけです",
        ));
    }
    // The Settings the run was made with (not today's: a changed Service Setting must not
    // change what the window bought).
    let settings = settings_of(&saved["settings"]);
    let view = features::open_view(data_root)?;
    let outcome = qrp_qql::portfolio::compile(&saved["query"], &|strategy| {
        strategies::portfolio_definition(data_root, strategy)
    })
    .and_then(|portfolio| {
        qrp_qql::portfolio::window_preview(
            &view,
            settings.as_ref(),
            &portfolio,
            run_index,
            window_index,
        )
    })
    .map_err(failure)?;
    let complete = previews.run(Priority::Interactive, Weight::Heavy, |job| {
        let result = strategies::window_preview(data_root, &view, &outcome);
        features::log_job(
            "qql_window",
            started,
            result.as_ref().map_or("ERROR", |_| "OK"),
            job,
        );
        result
    });
    let mut answer = complete?;
    if let Some(map) = answer.as_object_mut() {
        map.insert("query_id".into(), saved["query_id"].clone());
        map.insert("run_id".into(), saved["run_id"].clone());
        map.insert("run".into(), json!(run_index));
        map.insert("window".into(), json!(window_index));
        map.insert("label".into(), outcome.label);
    }
    Ok(Response::json(200, &answer))
}

/// The time of a new run in Unix milliseconds, one later than any run this process made
/// before, so two runs of one query never share a run id.
fn unique_millis() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = clock::now_millis();
    let mut previous = LAST.load(Ordering::Relaxed);
    loop {
        let next = now.max(previous + 1);
        match LAST.compare_exchange(previous, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(found) => previous = found,
        }
    }
}

/// The last day with daily bars of `view`, the data a result is made over.
fn data_last_day(view: &View) -> Option<String> {
    view.daily_market_coverage().map(|c| c.last.to_string())
}

/// The Settings a history line records (`None` when it ran with none).
fn settings_of(settings: &Value) -> Option<qrp_dsl::Settings> {
    match (
        settings["target_gross_budget_jpy"].as_u64(),
        settings["minimum_purchasable_lots"].as_u64(),
    ) {
        (Some(budget), Some(lots)) => Some(qrp_dsl::Settings {
            target_gross_budget_jpy: budget,
            minimum_purchasable_lots: lots,
        }),
        _ => None,
    }
}

/// A run as its result page and charts read it.
struct SavedRun<'a> {
    at: &'a str,
    caller: &'a str,
    query_id: &'a str,
    run_id: &'a str,
    query: &'a Value,
    code: &'a str,
    view: &'a Value,
    settings: &'a Value,
    elapsed_ms: u64,
    digest: &'a str,
    result: &'a Value,
    series: &'a Value,
    /// What the Strategy read of the series providers declared ([`crate::data_series`]).
    data_series: Option<Value>,
    data_last_day: Option<String>,
    /// The history line this result was run again from (`None` for the run just made).
    history: Option<&'a Value>,
}

fn saved_json(run: &SavedRun<'_>) -> Value {
    let mut saved = json!({
        "at": run.at,
        "caller": run.caller,
        "query_id": run.query_id,
        "run_id": run.run_id,
        "query": run.query,
        "code": run.code,
        "view": run.view,
        "settings": run.settings,
        "elapsed_ms": run.elapsed_ms,
        "result_digest": run.digest,
        "result": run.result,
        "series": run.series,
        "data_last_day": run.data_last_day,
    });
    if let Some(series) = &run.data_series {
        saved["data_series"] = series.clone();
    }
    if let Some(line) = run.history {
        // Run again from the history line: the code and data may be newer than its run's.
        saved["history"] = json!({
            "at": line["at"],
            "caller": line["caller"],
            "code": line["code"],
            "view": line["view"],
            "elapsed_ms": line["elapsed_ms"],
            "result_digest": line["result_digest"],
        });
        saved["same_as_history"] = json!(line["result_digest"] == json!(run.digest));
    }
    saved
}

/// The results run lately, to answer a page's reads (the result, its charts, an image) of one
/// run with one evaluation. Held in memory only, bounded, and keyed by the code and the data
/// view, so a new release or new data runs again. Kept as their JSON text, read back on each
/// hit: a parsed `Value` takes several times its text, and the bound is on what is held.
static LIVE: Mutex<Vec<(String, Arc<[u8]>)>> = Mutex::new(Vec::new());
const LIVE_ENTRIES: usize = 8;
const LIVE_BYTES: usize = 48 * 1024 * 1024;

/// The key of a held result: the run, the code, the data view and the saved Features it was
/// computed over (a query calls them by name and the latest version, so the same run read over
/// other Features is another result: [`qrp_feature::Library::fingerprint`]).
fn live_key(run_id: &str, code: &str, view: &Value, features: &str) -> String {
    format!("{run_id}|{code}|{}|{features}", view["number"])
}

/// The fingerprint of the saved Features of now, and which files the policy rates, the
/// swaps, the ECB's reference rates and the CFTC's reports (with the days they came out on) are (an import or a fetch
/// replaces the file, and the view's number does not know it).
fn features_tag(data_root: &Path) -> Result<String, Response> {
    let identity = |path: &Path| {
        qrp_data::fsys::file_identity(path)
            .map_or_else(|_| "-".to_owned(), |(a, b)| format!("{a}.{b}"))
    };
    let rates = identity(&qrp_data::PolicyRates::path(data_root));
    let swaps = identity(&qrp_data::FxSwaps::path(data_root));
    let reference = identity(&qrp_data::FxReference::path(data_root));
    let cot = format!(
        "{}.{}",
        identity(&qrp_data::Cot::path(data_root)),
        identity(&qrp_data::CotReleased::path(data_root))
    );
    qrp_feature::Library::load(data_root)
        .map(|library| {
            format!(
                "{}|{rates}|{swaps}|{reference}|{cot}",
                library.fingerprint()
            )
        })
        .map_err(|e| {
            Response::error(
                500,
                "QQL_INTERNAL",
                &format!("保存済みの分析指標を読めません: {e}"),
            )
        })
}

fn cache_get(key: &str) -> Option<Arc<Value>> {
    let text = {
        let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        let at = live.iter().position(|(k, _)| k == key)?;
        let entry = live.remove(at);
        let text = Arc::clone(&entry.1);
        live.insert(0, entry);
        text
    };
    serde_json::from_slice(&text).ok().map(Arc::new)
}

fn cache_put(key: String, value: Value) -> Arc<Value> {
    if let Ok(text) = serde_json::to_vec(&value)
        && text.len() <= LIVE_BYTES
    {
        let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
        live.retain(|(k, _)| *k != key);
        live.insert(0, (key, text.into()));
        while live.len() > LIVE_ENTRIES
            || live.iter().map(|(_, t)| t.len()).sum::<usize>() > LIVE_BYTES
        {
            live.pop();
        }
    }
    Arc::new(value)
}

/// The most entries `GET /api/qql/history` gives at once, and how far back from the file's
/// end one call looks (what is held meanwhile is one block of the file and the kept entries).
const HISTORY_ROWS: usize = 50;
const HISTORY_WITHIN: u64 = 16 * 1024 * 1024;

/// `GET /api/qql/history?limit=&kind=&before=`: the newest runs of the history, newest first,
/// without their queries (`at`, `caller`, `kind`, `query_id`, `run_id`, `outcome`,
/// `elapsed_ms`, `result_digest`, `about`: the Strategy, the assets and the period the query
/// names, `page`). `?run_id=`: that run's entry with its canonical `query`, to run again or
/// change. Nothing is run and nothing is written.
pub fn history(data_root: &Path, query: &str) -> Answer {
    let value = |key: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(name, _)| *name == key)
            .map(|(_, value)| crate::fx_view::unescaped(value))
            .filter(|value| !value.is_empty())
    };
    let invalid = |message: &str| Response::error(400, "QQL_INVALID_HISTORY_QUERY", message);
    let brief = |entry: &Value| {
        let query = &entry["query"];
        let mut about = serde_json::Map::new();
        for key in ["asset", "assets", "frame", "period", "from", "to"] {
            if !query[key].is_null() {
                about.insert(key.into(), query[key].clone());
            }
        }
        if query["strategy"]["id"].is_string() {
            about.insert(
                "strategy".into(),
                json!({"id": query["strategy"]["id"], "version": query["strategy"]["version"]}),
            );
        }
        json!({
            "at": entry["at"], "caller": entry["caller"], "kind": query["kind"],
            "query_id": entry["query_id"], "run_id": entry["run_id"],
            "outcome": entry["outcome"], "elapsed_ms": entry["elapsed_ms"],
            "result_digest": entry["result_digest"], "about": about,
            "page": entry["run_id"].as_str().map(|run| format!("/qql/run/{run}")),
        })
    };
    let failed = |error: std::io::Error| {
        features::internal(crate::error::Error::Op(format!(
            "read the QQL history: {error}"
        )))
    };
    if let Some(run) = value("run_id") {
        let mut found = history_line(data_root, &Saved::Run(&run))?;
        let mut one = brief(&found);
        one["query"] = found["query"].take();
        one["settings"] = found["settings"].take();
        return Ok(Response::json(200, &one));
    }
    let limit = match value("limit").map(|limit| limit.parse::<usize>()) {
        None => 20,
        Some(Ok(limit)) if (1..=HISTORY_ROWS).contains(&limit) => limit,
        Some(_) => return Err(invalid("limit は 1〜50 の整数です")),
    };
    let (kind, before) = (value("kind"), value("before"));
    let keep = |entry: &Value| {
        kind.as_deref()
            .is_none_or(|kind| entry["query"]["kind"] == kind)
            && before
                .as_deref()
                .is_none_or(|before| entry["at"].as_str().is_some_and(|at| at < before))
    };
    let (entries, all) = History::new(data_root)
        .newest(limit, HISTORY_WITHIN, &keep)
        .map_err(failed)?;
    let runs: Vec<Value> = entries.iter().map(brief).collect();
    Ok(Response::json(200, &json!({"runs": runs, "older": !all})))
}

/// The history line of the run, or of the query's latest successful run; 404 when none.
fn history_line(data_root: &Path, which: &Saved<'_>) -> Result<Value, Response> {
    let (key, id) = match which {
        Saved::Latest(id) => ("query_id", *id),
        Saved::Run(id) => ("run_id", *id),
    };
    let found = if qrp_qql::is_query_id(id) {
        History::new(data_root).find_ok(key, id)
    } else {
        Ok(None)
    };
    match found {
        Ok(Some(line)) if qrp_qql::portfolio::is_old_form(&line["query"]) => Err(Response::error(
            status("QQL_OLD_QUERY_FORM"),
            "QQL_OLD_QUERY_FORM",
            "この実行は vary より前の形で記録されていて、流し直せません",
        )),
        Ok(Some(line)) => Ok(line),
        Ok(None) => Err(Response::error(
            404,
            "NOT_FOUND",
            "この実行は履歴にありません",
        )),
        Err(error) => Err(features::internal(crate::error::Error::Op(format!(
            "read the QQL history: {error}"
        )))),
    }
}

/// `GET /api/qql/runs/<run id>/fx_day/<YYYY-MM-DD>[/<frame>]`: one trading day of an
/// `fx_trial` run (docs/spec/qql.md §2.11): the day's bars (one-minute ones unless `frame`
/// names another) and every trade held in it, run again from the run's query over the data of
/// now. Nothing is written.
fn fx_day(read: &Read<'_>, day: &str, frame: Option<&str>) -> Answer {
    let line = history_line(read.data_root, &read.which)?;
    if line["query"]["kind"] != "fx_trial" {
        return Err(Response::error(
            400,
            "QQL_INVALID_QUERY",
            "fx_day は fx_trial の実行だけで読めます",
        ));
    }
    let trial = fx_trial_query(read.data_root, &line["query"]).map_err(failure)?;
    // The trial is run again whole to cut the day out, so it is a heavy job of the scheduler
    // as the run was (AGENTS.md §6): days asked one after another wait their turn.
    let started = Instant::now();
    let out = read
        .previews
        .run(
            Priority::Interactive,
            Weight::Heavy,
            |job| -> Result<_, Response> {
                // Opened in the job's turn, not before it: a request that waits holds no view.
                let view = features::open_view(read.data_root)?;
                let kept = crate::fx_live::KeptTimes::new(read.data_root, trial.pair());
                let result = qrp_qql::fx_trial::day_with_times(
                    &view,
                    &trial,
                    day,
                    frame,
                    Some(&|t| kept.at(t)),
                );
                features::log_job(
                    "qql_fx_day",
                    started,
                    result.as_ref().map_or_else(|e| e.code, |_| "OK"),
                    job,
                );
                Ok(result)
            },
        )?
        .map_err(failure)?;
    Ok(Response::json(200, &out))
}

/// The result of a run in the history, run again from its line (the query and Settings it
/// ran with, over the code and data of now) unless it was run lately. Nothing is written.
fn live_result(read: &Read<'_>) -> Result<Arc<Value>, Response> {
    let (data_root, previews) = (read.data_root, read.previews);
    let line = history_line(data_root, &read.which)?;
    let run_id = line["run_id"].as_str().unwrap_or_default().to_owned();
    let mut view = features::open_view(data_root)?;
    let code = qrp_dsl::derived::code_tag().to_owned();
    let view_json = json!({
        "number": view.number(),
        "lineage": view.lineage(),
        "format": view.format(),
    });
    let key = live_key(&run_id, &code, &view_json, &features_tag(data_root)?);
    if let Some(hit) = cache_get(&key) {
        return Ok(hit);
    }
    // Two reads of one run at once (a page and its charts) run it once.
    static RERUN: Mutex<()> = Mutex::new(());
    let _guard = RERUN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = cache_get(&key) {
        return Ok(hit);
    }
    let started = Instant::now();
    let settings = settings_of(&line["settings"]);
    let (id, canonical, result, series) = evaluate(
        data_root,
        previews,
        &mut view,
        settings.as_ref(),
        &line["query"],
        Some(&run_id),
        started,
    )
    .map_err(failure)?;
    // The id the line recorded is the run's: a line from before the id was made another way
    // (docs/spec/qql.md) keeps the one it was made under.
    let id = line["query_id"].as_str().map_or(id, str::to_owned);
    let digest = qrp_qql::digest(&result);
    let saved = saved_json(&SavedRun {
        at: &clock::now_utc(),
        caller: line["caller"].as_str().unwrap_or("screen"),
        query_id: &id,
        run_id: &run_id,
        query: &canonical,
        code: &code,
        view: &view_json,
        settings: &line["settings"],
        elapsed_ms: started.elapsed().as_millis() as u64,
        digest: &digest,
        result: &result,
        series: &series,
        data_series: crate::data_series::of_query(&view, &canonical),
        data_last_day: data_last_day(&view),
        history: Some(&line),
    });
    Ok(cache_put(key, saved))
}

/// The name an image of a run is kept under: the run and the result drawn, so a run run again
/// into another result draws again.
fn image_key(run_id: &str, saved: &Value) -> String {
    let digest = saved["result_digest"].as_str().unwrap_or_default();
    format!("{run_id}-{}", &digest[..digest.len().min(12)])
}

/// The charts of a saved result (`qrp_qql::charts`, the same definitions the result page and
/// the conversation's images draw) as they go beside it: each whole, except each run's (its
/// equity bundle and sells: only `id`, `kind` and `title`), which grow with the runs of a grid.
/// Each has `data` (its definition's address); a run's also `run_charts` (the address of all
/// the run's charts at once, read as a run's series was); of a run also `image` (the PNG's
/// address) and `file` (where the PNG is kept once drawn).
fn chart_list(data_root: &Path, which: &Saved<'_>, saved: &Value) -> Vec<Value> {
    let mut charts = qrp_qql::charts::charts_with(saved, qrp_qql::charts::Scope::Listed);
    let base = match which {
        Saved::Latest(query) => format!("/api/qql/results/{query}/charts"),
        Saved::Run(run) => format!("/api/qql/runs/{run}/charts"),
    };
    for (n, chart) in charts.iter_mut().enumerate() {
        let id = chart["id"].as_str().unwrap_or_default().to_owned();
        chart["data"] = json!(format!("{base}/{id}"));
        if let Some(r) = qrp_qql::charts::chart_run(&id) {
            chart["run_charts"] = json!(format!("{base}/run:{r}"));
        }
        if let Saved::Run(run) = which {
            chart["image"] = json!(format!("{base}/{n}.png"));
            chart["file"] = json!(crate::chart_png::path(
                data_root,
                &image_key(run, saved),
                &id
            ));
        }
    }
    charts
}

/// `GET /api/qql/results/<query id>/charts` and `GET /api/qql/runs/<run id>/charts`: the
/// saved result's charts as [`chart_list`] gives them (also in the result itself).
fn charts(read: &Read<'_>) -> Answer {
    let saved = live_result(read)?;
    let mut out = json!({ "charts": chart_list(read.data_root, &read.which, &saved) });
    if let Saved::Run(id) = read.which {
        out["run_id"] = json!(id);
    }
    Ok(Response::json(200, &out))
}

/// One chart's whole definition: by its place `n` in the list, or by its id (a run's chart is
/// defined with its run's only).
fn find_chart(saved: &Value, chart: &str) -> Option<Value> {
    use qrp_qql::charts::{Scope, chart_run, charts_with};
    let listed = || charts_with(saved, Scope::Listed);
    let id = match chart.parse::<usize>() {
        Ok(n) => listed().get(n)?["id"].as_str()?.to_owned(),
        Err(_) => chart.to_owned(),
    };
    match chart_run(&id) {
        Some(r) => charts_with(saved, Scope::Run(r))
            .into_iter()
            .find(|c| c["id"] == id),
        None => listed().into_iter().find(|c| c["id"] == id),
    }
}

/// `GET .../charts/<n or id>`: one chart's whole definition. `GET .../charts/run:<r>`: all
/// run `r`'s charts, whole (`{"charts"}`).
fn chart_definition(read: &Read<'_>, chart: &str) -> Answer {
    let saved = live_result(read)?;
    if let Some(r) = chart.strip_prefix("run:").map(str::parse::<usize>) {
        let run = r
            .ok()
            .filter(|&r| r < saved["result"]["runs"].as_array().map_or(0, Vec::len));
        return match run {
            Some(r) => Ok(Response::json(
                200,
                &json!({"charts": qrp_qql::charts::charts_with(&saved, qrp_qql::charts::Scope::Run(r))}),
            )),
            None => Err(Response::error(404, "NOT_FOUND", "その流し方はありません")),
        };
    }
    match find_chart(&saved, chart) {
        Some(chart) => Ok(Response::json(200, &chart)),
        None => Err(Response::error(404, "NOT_FOUND", "その図はありません")),
    }
}

/// `GET /api/qql/runs/<run id>/charts/<n>.png`: chart `n` of the run as a PNG, drawn on the
/// first request and kept beside the run.
fn chart_image(read: &Read<'_>, n: usize) -> Answer {
    let saved = live_result(read)?;
    let (data_root, Saved::Run(id)) = (read.data_root, &read.which) else {
        return Err(Response::error(404, "NOT_FOUND", "no such API"));
    };
    let Some(chart) = find_chart(&saved, &n.to_string()) else {
        return Err(Response::error(
            404,
            "NOT_FOUND",
            "その番号の図はありません",
        ));
    };
    let path = crate::chart_png::path(
        data_root,
        &image_key(id, &saved),
        chart["id"].as_str().unwrap_or_default(),
    );
    let png = match std::fs::read(&path) {
        Ok(png) => png,
        Err(_) => {
            let started = Instant::now();
            let png = crate::chart_png::png(&qrp_qql::chart_svg::svg(&chart)).map_err(|e| {
                features::internal(crate::error::Error::Op(format!("draw the chart: {e}")))
            })?;
            let written = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| {
                    // One name per writer: two requests may draw the same chart at once.
                    static WRITERS: AtomicU64 = AtomicU64::new(0);
                    let aside = path.with_extension(format!(
                        "{}-{}.tmp",
                        std::process::id(),
                        WRITERS.fetch_add(1, Ordering::Relaxed)
                    ));
                    // A new file (never one already there, nor through a link left there).
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&aside)
                        .and_then(|mut file| std::io::Write::write_all(&mut file, &png))
                        .and_then(|()| std::fs::rename(&aside, &path))
                });
            if let Err(error) = written {
                return Err(features::internal(crate::error::Error::Op(format!(
                    "save the chart: {error}"
                ))));
            }
            features::log("qql_chart", started, "OK");
            png
        }
    };
    Ok(Response {
        status: 200,
        content_type: "image/png",
        body: png,
        cacheable: false,
        gzipped: false,
        stream: None,
        retry_after: None,
    })
}

/// Which saved result to read: a query's latest run, or one run by its id.
enum Saved<'a> {
    Latest(&'a str),
    Run(&'a str),
}

/// `GET /api/qql/results/<query id>`: the latest successful run of the query, without its
/// series (`series_runs`: how many runs have one, 0 for a search) and with its `charts`
/// ([`chart_list`]: the page draws them without reading the result again; a run's series is
/// read as its `equity:<run>` chart). `GET /api/qql/runs/<run id>`: the same of one run,
/// whichever run of its query is the latest.
fn result(read: &Read<'_>) -> Answer {
    let mut saved = (*live_result(read)?).clone();
    saved["charts"] = json!(chart_list(read.data_root, &read.which, &saved));
    let runs = saved
        .as_object_mut()
        .and_then(|m| m.remove("series"))
        .and_then(|series| series["equity"].as_array().map(Vec::len))
        .unwrap_or(0);
    saved["series_runs"] = json!(runs);
    Ok(Response::json(200, &saved))
}

#[cfg(test)]
mod extent_tests {
    use super::*;

    /// The digest of a run kept nowhere is the one of what the period answered: the bars read
    /// outside the period and what the place held come in as the minutes pass or as a start falls
    /// on another minute, and must not change it.
    #[test]
    fn the_digest_of_an_unkept_run_leaves_out_how_much_data_was_read() {
        let answer = |evaluated: u64, held_minutes: u64, held_mb: u64| {
            json!({
                "rows": [["2026-12-01T03:35+09:00", "long", 99.965]], "total_rows": 1,
                "summary": {"long": {"trades": 1}},
                "bars_in_period": 5760, "bars_evaluated": evaluated,
                "held": {"first_day": "2026-11-22T06:00+09:00", "minutes": held_minutes},
                "held_mb": held_mb, "held_limit_mb": 450,
            })
        };
        let digest = |answer: &Value| core_digest(answer);
        assert_eq!(
            digest(&answer(8640, 43_200, 1)),
            digest(&answer(8642, 43_205, 2))
        );
        // What the period answered still counts.
        let mut other = answer(8640, 43_200, 1);
        other["rows"][0][2] = json!(99.966);
        assert_ne!(digest(&answer(8640, 43_200, 1)), digest(&other));
        let mut fewer = answer(8640, 43_200, 1);
        fewer["bars_in_period"] = json!(5472);
        assert_ne!(digest(&answer(8640, 43_200, 1)), digest(&fewer));
        // A kept run's digest is of the whole answer, as before.
        assert_ne!(
            qrp_qql::digest(&answer(8640, 43_200, 1)),
            qrp_qql::digest(&answer(8642, 43_200, 1))
        );
        // What differs between two builds is the memory held alone: the whole digest differs,
        // the core (`result_digest_core`, given beside it) does not.
        assert_ne!(
            qrp_qql::digest(&answer(8640, 43_200, 49)),
            qrp_qql::digest(&answer(8640, 43_200, 22))
        );
        assert_eq!(
            core_digest(&answer(8640, 43_200, 49)),
            core_digest(&answer(8640, 43_200, 22))
        );
    }
}
