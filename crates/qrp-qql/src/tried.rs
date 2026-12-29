//! The ledger of what was tried (docs/spec/qql.md §5): one small JSON line per successful
//! run of a kind whose tries are counted, appended to `qql/tried.jsonl` in the data root.
//! A line holds what the counts read and nothing else: no query text and no result.
//!
//! The counts themselves ([`count_portfolio`], [`count_fx`]) read rows, whether a row was
//! made from a line of the history ([`row`]) or read from the ledger: the two give the same
//! numbers by construction.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::fx_trial_vary::{self, Before, Tried};
use crate::portfolio::{EarlierSharpe, Prior};

/// The `kind` of a row that stands for a line of the history that did not parse when the
/// ledger was made from it: it may have been a try, so a count that meets it is incomplete.
pub const UNREADABLE: &str = "unreadable";

/// Appends are one line each, one at a time.
static APPEND: Mutex<()> = Mutex::new(());

/// `qql/tried.jsonl` of a data root.
pub struct Ledger {
    path: PathBuf,
}

impl Ledger {
    pub fn new(data_root: &Path) -> Ledger {
        Ledger {
            path: data_root.join("qql").join("tried.jsonl"),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends one row as one line.
    pub fn append(&self, row: &Value) -> io::Result<()> {
        let mut line = serde_json::to_vec(row).map_err(io::Error::other)?;
        line.push(b'\n');
        let _guard = APPEND.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(&line)?;
        file.sync_data()
    }

    /// Every row, in the order written, and how many non-empty lines did not parse (a torn
    /// line may have been a row). A ledger not yet written is empty.
    pub fn rows(&self) -> io::Result<(Vec<Value>, usize)> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
            Err(e) => return Err(e),
        };
        let (mut rows, mut unreadable) = (Vec::new(), 0);
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            match serde_json::from_str(line) {
                Ok(row) => rows.push(row),
                Err(_) => unreadable += 1,
            }
        }
        Ok((rows, unreadable))
    }

    /// Writes `rows` in place of the ledger: to a file beside it, renamed over it once
    /// whole.
    pub fn replace(&self, rows: &[Value]) -> io::Result<()> {
        let _guard = APPEND.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let beside = self.path.with_extension("jsonl.new");
        let mut file = fs::File::create(&beside)?;
        for row in rows {
            let mut line = serde_json::to_vec(row).map_err(io::Error::other)?;
            line.push(b'\n');
            file.write_all(&line)?;
        }
        file.sync_data()?;
        fs::rename(&beside, &self.path)
    }
}

/// The trial keys of the runs of a `portfolio` query under the Settings its line recorded
/// (`Portfolio::trial_keys`), or `None` when the query cannot be compiled again.
pub type Keys<'a> = &'a dyn Fn(&Value, &Value) -> Option<Vec<Option<String>>>;

/// The ledger's row of a line of the history (the line as [`crate::Entry`] writes it), or
/// `None` when the line is not a try that is counted: a run that failed, a kind without
/// counts, or a `portfolio` whose strategy was a definition written in the query. With
/// `family`, a `portfolio` line of another saved Strategy is `None` too (its keys are not
/// made).
pub fn row(line: &Value, keys: Keys<'_>, family: Option<&str>) -> Option<Value> {
    if line["outcome"] != "OK" {
        return None;
    }
    let query = &line["query"];
    let mut row = json!({
        "kind": query["kind"],
        "at": line["at"],
        "run_id": line["run_id"],
        "query_id": line["query_id"],
    });
    match query["kind"].as_str()? {
        "portfolio" => {
            // A line whose strategy was a definition written in the query names no saved
            // Strategy, whatever its `source` says; the lines before the field was written
            // are believed.
            if line["named"].as_bool() == Some(false) {
                return None;
            }
            let of = query["source"]["id"].as_str()?;
            if family.is_some_and(|family| family != of) {
                return None;
            }
            row["family"] = json!(of);
            row["settings"] = line["settings"].clone();
            row["sharpes"] = line["sharpes"].clone();
            row["keys"] = json!(keys(query, &line["settings"]));
        }
        "fx_trial_vary" => match fx_trial_vary::tried(query) {
            Some(tried) => row["tried"] = tried.row(),
            None => row["unreadable"] = json!(true),
        },
        "fx_trial" | "fx_trial_pairs" => match fx_trial_vary::trial_shape(query) {
            Some(((from, to), shape)) => {
                row["shape"] = json!(shape);
                row["period"] = json!([from, to]);
            }
            None => row["unreadable"] = json!(true),
        },
        _ => return None,
    }
    Some(row)
}

/// Counts a `portfolio` row of the saved Strategy `family` into `prior`; `seen` is of the
/// rows counted so far (the same query under the same Settings is one try).
pub fn count_portfolio(
    prior: &mut Prior,
    seen: &mut HashSet<(String, String)>,
    family: &str,
    row: &Value,
) {
    if row["kind"] != "portfolio" || row["family"].as_str() != Some(family) {
        return;
    }
    prior.lines_read += 1;
    // The same query under other Service Settings is another try.
    let once = (
        row["query_id"].as_str().unwrap_or_default().to_owned(),
        row["settings"].to_string(),
    );
    if !seen.insert(once) {
        return;
    }
    // The Sharpe ratios that run kept, and the sample they were measured over.
    if let (Some(sample), Some(runs)) = (
        row["sharpes"]["sample"].as_str(),
        row["sharpes"]["runs"].as_array(),
    ) {
        for run in runs {
            if let (Some(trial), Some(sharpe)) =
                (run["trial"].as_str(), run["sharpe_daily"].as_f64())
            {
                prior.sharpes.push(EarlierSharpe {
                    sample: sample.to_owned(),
                    trial: trial.to_owned(),
                    sharpe,
                });
            }
        }
    }
    match row["keys"].as_array() {
        Some(keys) => {
            if keys.iter().any(Value::is_null) {
                prior.lines_unreadable += 1;
            }
            prior
                .keys
                .extend(keys.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        None => prior.lines_unreadable += 1,
    }
}

/// Counts a row of an FX trial into `counted`, for the `fx_trial_vary` whose own is `own`;
/// `seen` is of the queries counted so far (the same query run again tried nothing more).
pub fn count_fx(counted: &mut Before, seen: &mut HashSet<String>, own: &Tried, row: &Value) {
    let kind = row["kind"].as_str().unwrap_or_default();
    let trial = matches!(kind, "fx_trial" | "fx_trial_pairs");
    if kind != "fx_trial_vary" && !trial {
        return;
    }
    if !seen.insert(row["query_id"].as_str().unwrap_or_default().to_owned()) {
        return;
    }
    if trial {
        // A trial of chosen values of these rules that saw the days now held: looked at by
        // hand, it tells as much as a search does.
        match (
            row["shape"].as_str(),
            row["period"][0].as_i64(),
            row["period"][1].as_i64(),
        ) {
            (Some(shape), Some(from), Some(to)) if shape == own.shape => {
                counted.add_trial(own, (from, to));
            }
            (Some(_), Some(_), Some(_)) => {}
            _ => counted.lines_unreadable += 1,
        }
        return;
    }
    match Tried::of_row(&row["tried"]) {
        Some(earlier) if earlier.family == own.family => counted.add(own, &earlier),
        // The same rules with other names varied.
        Some(earlier) if earlier.shape == own.shape => counted.add_looks(own, &earlier),
        Some(_) => {}
        None => counted.lines_unreadable += 1,
    }
}
