//! The sweeps of `qrp_qql::fx_sweep` over HTTP (docs/spec/qql.md 2.11f; 旧Issue 1852): a grid
//! of an `fx_trial_vary` of more runs than the synchronous query takes, worked through a block
//! at a time on the Service's scheduler, with its progress, a stop, the rows done by the page,
//! and a go-on.
//!
//! Stage 1 keeps nothing: a sweep and its rows are in this process's memory and are gone when
//! the Service starts again, and it runs only over bars that are kept nowhere (the made-up
//! pair, or while the demo is active), as the synchronous sweep over them does: a sweep over
//! real bars is a try the ledger of tries must count, and that is not made yet.
//!
//! - `POST /api/qql/sweeps` `{"query", "block"?}`: begins one. 202 with its status.
//! - `GET /api/qql/sweeps`, `GET /api/qql/sweeps/<id>`: the status.
//! - `GET /api/qql/sweeps/<id>/rows?offset=&limit=&order_by=`: a page of the rows done.
//! - `POST /api/qql/sweeps/<id>/cancel`, `…/resume`, `…/delete`.
//!
//! Not on the LAN, the remote entry or the public demo (each passes only the routes it lists).

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use qrp_data::schedule::{Priority, Weight};
use qrp_qql::QqlError;
use qrp_qql::fx_sweep::{self, MAX_SWEEP_RUNS, Outcome, SweepPlan, Table, Work};
use serde_json::{Value, json};

use crate::features::{self, Previews};
use crate::http::Response;

type Answer = Result<Response, Response>;

/// The most sweeps going or waiting at once. A sweep is a heavy job of the Service's
/// scheduler like a synchronous sweep: the rooms are shared, and a judgment of today's goes
/// first (runtime.md 3.1).
const MOST_GOING: usize = 2;
/// The most sweeps kept (their rows are held in memory until they are deleted).
const MOST_KEPT: usize = 4;
/// What the rows of all the sweeps kept may take, by what they will take when done (a cell is
/// a number and a mark: 9 bytes).
const MOST_BYTES: usize = 512 * 1024 * 1024;
/// What a page returns at most (as a search of QQL).
const MOST_PAGE: usize = 10_000;

#[derive(Clone, PartialEq, Debug)]
enum State {
    /// Begun, and waiting for its turn on the scheduler.
    Waiting,
    Running,
    Complete,
    /// Stopped by a request: the rows done are kept and it can go on.
    Cancelled,
    /// Ended by an error: the rows done are kept and it can go on (when the cause is gone).
    Failed(String),
}

impl State {
    fn name(&self) -> &'static str {
        match self {
            State::Waiting => "waiting",
            State::Running => "running",
            State::Complete => "complete",
            State::Cancelled => "cancelled",
            State::Failed(_) => "failed",
        }
    }

    fn going(&self) -> bool {
        matches!(self, State::Waiting | State::Running)
    }
}

struct Sweep {
    /// `<this start's mark>-<number>`: a number this Service gave in an earlier start names nothing now.
    id: String,
    plan: SweepPlan,
    table: Mutex<Table>,
    stop: AtomicBool,
    state: Mutex<State>,
    block: usize,
    /// The made-up pair's bars, or the demo's.
    made_up: bool,
    /// The time spent running (the passes that ended), and the pass going: when it began and
    /// how many runs were done then.
    worked: Mutex<(Duration, Option<(Instant, usize)>)>,
}

static SWEEPS: Mutex<Vec<Arc<Sweep>>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

/// A mark of this start of the Service (8 hex digits from the clock and the process), in every id.
/// After a restart the numbers begin again at 1, so without it an id kept from before would name
/// another sweep; with it the id of an earlier start is always unknown (404).
fn boot_mark() -> &'static str {
    static MARK: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    MARK.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        let mixed =
            (nanos ^ (u64::from(std::process::id()) << 32)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        format!("{:08x}", (mixed >> 32) as u32)
    })
}

fn sweeps() -> std::sync::MutexGuard<'static, Vec<Arc<Sweep>>> {
    SWEEPS.lock().unwrap_or_else(|e| e.into_inner())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The process's peak memory in bytes (`VmHWM`), where the system says it.
fn peak_rss_bytes() -> Option<u64> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))?
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()
        .map(|kb| kb * 1024)
}

impl Sweep {
    /// What the sweep is made of: the query, the input data and the build. `data` is null until the
    /// first block has said which data it reads (a sweep that has not begun to run).
    fn fingerprint(&self, stamp: &str) -> Value {
        json!({
            "query": self.plan.fingerprint(),
            "data": (!stamp.is_empty()).then_some(stamp),
            "build": crate::build_id(),
        })
    }

    /// What the sweep is, as every answer says it. `done` is the runs from the first on that
    /// have their row; the rate and the time left are of the pass going (or of the last).
    fn status(&self) -> Value {
        let state = lock(&self.state).clone();
        let (done, stamp) = {
            let table = lock(&self.table);
            (table.len(), table.stamp().to_owned())
        };
        let total = self.plan.total();
        let (spent, pass) = {
            let worked = lock(&self.worked);
            (worked.0, worked.1)
        };
        let (running, rate) = match pass {
            Some((began, from)) => {
                let took = began.elapsed();
                let rate = (done > from && took.as_secs_f64() > 0.0)
                    .then(|| (done - from) as f64 / took.as_secs_f64());
                (spent + took, rate)
            }
            None => (spent, None),
        };
        let remaining_ms = match (&state, rate) {
            (State::Complete, _) => Some(0),
            (_, Some(rate)) if rate > 0.0 => Some(((total - done) as f64 / rate * 1000.0) as u64),
            _ => None,
        };
        let complete = state == State::Complete;
        let mut out = json!({
            "sweep": self.id,
            "state": state.name(),
            "complete": complete,
            "done": done,
            "total": total,
            "running_ms": running.as_millis() as u64,
            "runs_per_s": rate.map(|r| r.round()),
            "remaining_ms": remaining_ms,
            "cancel_requested": self.stop.load(Ordering::Relaxed) && state.going(),
            "fingerprint": self.fingerprint(&stamp),
            "columns": self.plan.columns(),
            "block": self.block,
            "peak_rss_bytes": peak_rss_bytes(),
            "kept": false,
            "note": if complete {
                "終わりました。行はこの Service のメモリにだけあり、Service を起こし直すと消えます。"
            } else {
                "途中の結果です（done は先頭から続けて終わった通りの数。残りはまだ流れていないか、止まっています）。行はこの Service のメモリにだけあり、Service を起こし直すと消えます。"
            },
        });
        if let State::Failed(message) = state {
            out["error"] = json!(message);
        }
        out
    }
}

/// The data's identity for a go-on: what the runs read of the view (the bars of the pairs
/// they read and Japan's calendar, as a digest) with the view's format and the code; so that
/// a view published since (other bars, other series) does not stop a sweep from going on
/// when what the runs read is what it was (旧Issue 2088). When the runs read something else
/// of the Data Plane (a policy rate, a swap, a report of the CFTC, bars of another kind),
/// the view's number and lineage: any publish since is another stamp.
fn stamp_of(plan: &SweepPlan, view: &qrp_data::View) -> String {
    match plan.reads_digest(view) {
        Some(reads) => json!({
            "reads": reads,
            "format": view.format(),
            "code": qrp_dsl::derived::code_tag(),
        }),
        None => json!({
            "number": view.number(),
            "lineage": view.lineage(),
            "format": view.format(),
            "code": qrp_dsl::derived::code_tag(),
        }),
    }
    .to_string()
}

fn refused(error: QqlError) -> Response {
    let status = match error.code {
        "QQL_TOO_LARGE" | "QQL_INVALID_QUERY" => 400,
        "QQL_SWEEP_MISMATCH" => 409,
        "QQL_INTERNAL" => 500,
        _ => 400,
    };
    Response::json(
        status,
        &json!({"error": {"code": error.code, "message": error.message}}),
    )
}

fn not_found() -> Response {
    Response::error(
        404,
        "QQL_SWEEP_NOT_FOUND",
        "その番号の掃引はありません（番号が違うか、Service を起こし直した・削除したので消えています。掃引は Service のメモリにだけあります）",
    )
}

fn find(id: &str) -> Result<Arc<Sweep>, Response> {
    sweeps()
        .iter()
        .find(|s| s.id == id)
        .cloned()
        .ok_or_else(not_found)
}

pub fn route(
    data_root: &Path,
    previews: &Arc<Previews>,
    method: &str,
    segments: &[&str],
    body: &Value,
) -> Option<Answer> {
    Some(match (method, segments) {
        ("POST", []) => begin(data_root, previews, body),
        ("GET", []) => {
            let all: Vec<Value> = sweeps().iter().map(|s| s.status()).collect();
            Ok(Response::json(200, &json!({"sweeps": all})))
        }
        ("GET", [id]) => find(id).map(|s| Response::json(200, &s.status())),
        ("POST", [id, "cancel"]) => find(id).map(|s| {
            // A sweep that has ended has nothing to stop: its status is what it ended as.
            if lock(&s.state).going() {
                s.stop.store(true, Ordering::Relaxed);
            }
            Response::json(200, &s.status())
        }),
        ("POST", [id, "resume"]) => find(id).and_then(|s| resume(data_root, previews, &s)),
        ("POST", [id, "delete"]) => find(id).and_then(|s| {
            if lock(&s.state).going() {
                return Err(Response::error(
                    409,
                    "QQL_SWEEP_GOING",
                    "流れている掃引は消せません（先に cancel）",
                ));
            }
            sweeps().retain(|other| other.id != s.id);
            Ok(Response::json(200, &json!({"deleted": s.id})))
        }),
        _ => return None,
    })
}

/// `GET /api/qql/sweeps/<id>/rows?offset=&limit=&order_by=`.
pub fn rows(id: &str, query: &str) -> Answer {
    let sweep = find(id)?;
    let value = |key: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(name, _)| *name == key)
            .map(|(_, value)| crate::fx_view::unescaped(value))
            .filter(|value| !value.is_empty())
    };
    let invalid = |message: &str| Response::error(400, "QQL_INVALID_SWEEP_PAGE", message);
    let number = |key: &str, or: usize| -> Result<usize, Response> {
        match value(key) {
            None => Ok(or),
            Some(text) => text
                .parse::<usize>()
                .map_err(|_| invalid(&format!("{key} は 0 以上の整数です"))),
        }
    };
    let offset = number("offset", 0)?;
    let limit = number("limit", 200)?;
    if limit == 0 || limit > MOST_PAGE {
        return Err(invalid(&format!("limit は 1〜{MOST_PAGE} です")));
    }
    let columns = sweep.plan.columns();
    let order = match value("order_by") {
        None => None,
        Some(text) => {
            let mut parts = text.split_whitespace();
            let name = parts.next().unwrap_or_default();
            let descending = match parts.next() {
                None | Some("asc") => false,
                Some("desc") => true,
                Some(_) => return Err(invalid("order_by は「列」か「列 desc」です")),
            };
            if parts.next().is_some() {
                return Err(invalid("order_by は「列」か「列 desc」です"));
            }
            let column = columns
                .iter()
                .position(|c| *c == name)
                .ok_or_else(|| invalid(&format!("order_by の列 {name} がありません")))?;
            Some((column, descending, text))
        }
    };
    // One look at the table gives the page and the count it is of.
    let (page, done, alike, stamp) = {
        let table = lock(&sweep.table);
        let (page, done) = table
            .page(offset, limit, order.as_ref().map(|(c, d, _)| (*c, *d)))
            .map_err(|e| invalid(&e.message))?;
        (page, done, table.alike().clone(), table.stamp().to_owned())
    };
    let state = lock(&sweep.state).clone();
    let complete = state == State::Complete;
    let mut out = json!({
        "sweep": sweep.id,
        "fingerprint": sweep.fingerprint(&stamp),
        "kind": "fx_trial_vary",
        "complete": complete,
        "state": state.name(),
        "done": done,
        "total": sweep.plan.total(),
        "offset": offset,
        "limit": limit,
        "order_by": order.map(|(_, _, text)| text),
        "columns": columns,
        "rows": page,
        "kept": false,
    });
    if let Value::Object(map) = &mut out {
        for (key, value) in alike {
            map.entry(key).or_insert(value);
        }
        if !complete {
            map.insert(
                "note".into(),
                json!("途中の結果です。順位（order_by）と offset は、終わった done 通りの中のものです（残りが終わると変わります）。"),
            );
        }
    }
    Ok(Response::json(200, &out))
}

/// `POST /api/qql/sweeps`.
fn begin(data_root: &Path, previews: &Arc<Previews>, body: &Value) -> Answer {
    let query = &body["query"];
    if query["kind"] != "fx_trial_vary" {
        return Err(Response::error(
            400,
            "QQL_INVALID_QUERY",
            "query は kind が fx_trial_vary の問い合わせです（格子の vary だけ。1,000,000 通りまで）",
        ));
    }
    let block = match &body["block"] {
        Value::Null => 0,
        other => other
            .as_u64()
            .filter(|b| (1..=10_000).contains(b))
            .ok_or_else(|| {
                Response::error(400, "QQL_INVALID_QUERY", "block は 1〜10000 の整数です")
            })? as usize,
    };
    let plan = SweepPlan::new(query).map_err(refused)?;
    // Bars kept nowhere only (see the head of this file).
    let made_up = query["asset"]
        .as_str()
        .is_some_and(|asset| qrp_qql::fx::made_up_pair_of(asset).is_some());
    if !made_up && !crate::demo::active(data_root) {
        return Err(Response::error(
            409,
            "QQL_SWEEP_REAL_DATA",
            "第一段の掃引は、記録に残らない足（架空のペア DIG/JPY、または合成データのデモ）だけで流せます。実データの値振りは、試した数の帳面に数える形ができるまで、同期の fx_trial_vary（10,000 通りまで）を使います",
        ));
    }
    if made_up && !crate::fx_synthetic::active(data_root) {
        return Err(Response::error(
            409,
            "FX_SYNTHETIC_OFF",
            "架空のペア（DIG/JPY）は入っていません。為替の画面で入れると試算できます",
        ));
    }
    let bytes = plan.total() * plan.columns().len() * 9;
    {
        let all = sweeps();
        if all.iter().filter(|s| lock(&s.state).going()).count() >= MOST_GOING {
            return Err(Response::error(
                429,
                "QQL_SWEEP_BUSY",
                &format!(
                    "流れている掃引が{MOST_GOING}本あります。終わるか cancel してから始めます"
                ),
            ));
        }
        let held: usize = all
            .iter()
            .map(|s| s.plan.total() * s.plan.columns().len() * 9)
            .sum();
        if all.len() >= MOST_KEPT || held + bytes > MOST_BYTES {
            return Err(Response::error(
                429,
                "QQL_SWEEP_FULL",
                &format!(
                    "掃引の行を持てる量（{MOST_KEPT}本・約{}MB）を超えます。終わった掃引を delete してから始めます（掃引は{MAX_SWEEP_RUNS}通りまで、メモリにだけ持ちます）",
                    MOST_BYTES / 1024 / 1024
                ),
            ));
        }
    }
    let sweep = Arc::new(Sweep {
        id: format!("{}-{}", boot_mark(), NEXT.fetch_add(1, Ordering::Relaxed)),
        table: Mutex::new(Table::new(&plan, "")),
        plan,
        stop: AtomicBool::new(false),
        state: Mutex::new(State::Waiting),
        block,
        made_up,
        worked: Mutex::new((Duration::ZERO, None)),
    });
    sweeps().push(Arc::clone(&sweep));
    let status = sweep.status();
    spawn(data_root, previews, sweep);
    Ok(Response::json(202, &status))
}

/// `POST /api/qql/sweeps/<id>/resume`.
fn resume(data_root: &Path, previews: &Arc<Previews>, sweep: &Arc<Sweep>) -> Answer {
    {
        let mut state = lock(&sweep.state);
        match &*state {
            State::Waiting | State::Running => {
                return Err(Response::error(
                    409,
                    "QQL_SWEEP_GOING",
                    "この掃引は流れています",
                ));
            }
            State::Complete => {
                return Err(Response::error(
                    409,
                    "QQL_SWEEP_COMPLETE",
                    "この掃引は終わっています（続きはありません）",
                ));
            }
            State::Cancelled | State::Failed(_) => *state = State::Waiting,
        }
    }
    sweep.stop.store(false, Ordering::Relaxed);
    let status = sweep.status();
    spawn(data_root, previews, Arc::clone(sweep));
    Ok(Response::json(202, &status))
}

/// Ends the sweep's state as `Failed` if its thread ends without having said how.
struct Ends(Arc<Sweep>);

impl Drop for Ends {
    fn drop(&mut self) {
        let mut state = lock(&self.0.state);
        if state.going() {
            *state = State::Failed("掃引の流れが途中で終わりました（内部のエラー）".into());
        }
        let mut worked = lock(&self.0.worked);
        if let Some((began, _)) = worked.1.take() {
            worked.0 += began.elapsed();
        }
    }
}

fn spawn(data_root: &Path, previews: &Arc<Previews>, sweep: Arc<Sweep>) {
    let (data_root, previews) = (data_root.to_owned(), Arc::clone(previews));
    std::thread::spawn(move || {
        let _ends = Ends(Arc::clone(&sweep));
        let outcome = previews.run(Priority::Batch, Weight::Heavy, |_| {
            // The turn has come.
            *lock(&sweep.state) = State::Running;
            let from = lock(&sweep.table).len();
            {
                let mut worked = lock(&sweep.worked);
                worked.1 = Some((Instant::now(), from));
            }
            let view = if sweep.made_up {
                crate::qql::made_up_view(&data_root)
            } else {
                features::open_view(&data_root)
            }
            .map_err(|_| {
                QqlError::new(
                    "DATA_PLANE_UNAVAILABLE",
                    "足を読めません（架空のペアの取り込み中か、データが開けません）",
                )
            })?;
            let kept = crate::fx_live::KeptTimes::new(&data_root, sweep.plan.pair());
            let times = |t| kept.at(t);
            let work = Work {
                view: &view,
                stamp: &stamp_of(&sweep.plan, &view),
                times: Some(&times),
                stop: &sweep.stop,
                block: sweep.block,
            };
            fx_sweep::run(&sweep.plan, &sweep.table, &work, &mut |_| {})
        });
        let mut state = lock(&sweep.state);
        *state = match outcome {
            Ok(Outcome::Complete) => State::Complete,
            Ok(Outcome::Cancelled) => State::Cancelled,
            Err(error) => State::Failed(format!("{}: {}", error.code, error.message)),
        };
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sweep that has not run a block yet does not know its data: the answer says so (null),
    /// not an empty string.
    #[test]
    fn the_data_of_a_sweep_that_has_not_begun_is_null_not_an_empty_string() {
        let query = json!({
            "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
            "from": "2024-02-29T06:00", "to": "2024-03-02T06:00",
            "let": {"ma": "rolling_mean(m.close, n)"},
            "long": {"entry": "m.close > ma", "max_bars": "held"},
            "slippage_bps": 0,
            "vary": [{"name": "n", "values": [2, 3]}, {"name": "held", "values": [1, 2]}],
        });
        let plan = SweepPlan::new(&query).unwrap();
        let sweep = Sweep {
            id: "00000000-1".into(),
            table: Mutex::new(Table::new(&plan, "")),
            plan,
            stop: AtomicBool::new(false),
            state: Mutex::new(State::Waiting),
            block: 1000,
            made_up: true,
            worked: Mutex::new((Duration::ZERO, None)),
        };
        assert_eq!(sweep.fingerprint("")["data"], Value::Null);
        assert_eq!(sweep.fingerprint("stamp-1")["data"], json!("stamp-1"));
        assert_eq!(sweep.status()["fingerprint"]["data"], Value::Null);
    }
}
