//! A sweep: the runs of an `fx_trial_vary` grid worked through a block at a time, with no
//! upper count of runs but what memory allows (docs/spec/qql.md 2.11c; 旧Issue 1852,
//! whose measurements and design notes are not in the repository).
//!
//! The synchronous `fx_trial_vary` makes every run's values when the query is read, so it
//! stops at [`crate::fx_trial_vary::MAX_RUNS`]. A sweep makes a run's values from its
//! number (the later name turns faster, as in the grid), makes the trials of a block of runs,
//! runs them with the same [`crate::fx_trial::briefs`] and takes each row with the same
//! [`Rows::add`] as the synchronous query, and drops the trials. What it holds is the rows,
//! packed: a number and a mark of what it was (null, whole, fractional).
//!
//! First stage (nothing is stored; a sweep is gone when the Service starts again):
//! - a grid only (`vary` with `values`); `sample`, `narrow`, `refine`, `hold`, `roll`,
//!   `chance`, `effects`, `days`, `daily`, `assets` and `auto` are refused, since they hold
//!   tables across runs or add stages;
//! - the rows done are always a prefix of the runs: [`run`] stopped by `stop` (or failed)
//!   leaves the rows of the runs that finished, and the next [`run`] on the same table goes on
//!   at the next number, if the sweep's fingerprint and the data's stamp are the same.

use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use serde_json::{Number, Value};
use sha2::{Digest, Sha256};

use crate::QqlError;
use crate::fx_trial::{FxTrial, Times, briefs};
use crate::fx_trial_vary::{self, BLOCK, FxTrialVary, MAX_AXES, Rows};

/// The most runs of one sweep in the first stage: what the rows packed take (about 160 bytes
/// a run with six names) is what is held, and nothing is stored.
pub const MAX_SWEEP_RUNS: usize = 1_000_000;

/// The keys of an `fx_trial_vary` query a sweep does not take (each holds a table across
/// runs, adds stages, or reads the runs another way).
const NOT_TAKEN: [&str; 12] = [
    "sample", "auto", "narrow", "refine", "hold", "roll", "chance", "effects", "days", "daily",
    "assets", "stream",
];

fn invalid(message: impl Into<String>) -> QqlError {
    QqlError::new("QQL_INVALID_QUERY", message)
}

/// What a sweep is: the names and their values, and the shape every run has.
pub struct SweepPlan {
    /// The query read with two values of each name: the names, the columns and the rules,
    /// checked once. Not the runs.
    shape: FxTrialVary,
    /// The values of each name, in the order written.
    axes: Vec<Vec<Value>>,
    total: usize,
    fingerprint: String,
}

impl SweepPlan {
    /// Reads an `fx_trial_vary` query (`kind` as the caller likes) as a sweep. Everything the
    /// query says is checked here that can be checked without making every run: the values
    /// of each name are finite, differ and number two at least; the rules are made for two
    /// values of each name, and for every run of the corners (each name at its first and its
    /// last value). A run between that cannot be made fails when its block runs
    /// ([`run`] keeps the rows before it).
    pub fn new(query: &Value) -> Result<SweepPlan, QqlError> {
        let object = query
            .as_object()
            .ok_or_else(|| invalid("query はオブジェクトです"))?;
        if let Some(key) = NOT_TAKEN
            .iter()
            .find(|key| object.get(**key).is_some_and(|v| !v.is_null()))
        {
            return Err(invalid(format!(
                "sweep に {key} は書けません（第一段は格子の vary だけです。{key} は通りをまたぐ表か段を持つ形です）"
            )));
        }
        let shape_error = || {
            invalid(format!(
                "vary は {{\"name\": 名前, \"values\": [数, …]}} の並びです（1〜{MAX_AXES}個。values は2個以上の数）"
            ))
        };
        let axes_written = object
            .get("vary")
            .and_then(Value::as_array)
            .filter(|axes| !axes.is_empty() && axes.len() <= MAX_AXES)
            .ok_or_else(shape_error)?;
        let mut axes: Vec<Vec<Value>> = Vec::new();
        let mut names: Vec<&str> = Vec::new();
        let mut total = 1usize;
        for axis in axes_written {
            let axis = axis
                .as_object()
                .filter(|a| a.len() == 2)
                .ok_or_else(shape_error)?;
            let name = axis
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(shape_error)?;
            let values = axis
                .get("values")
                .and_then(Value::as_array)
                .filter(|of| {
                    of.len() >= 2 && of.iter().all(|v| v.as_f64().is_some_and(f64::is_finite))
                })
                .ok_or_else(shape_error)?;
            // Numbers by what they are worth: `1` and `1.0` are one value.
            let mut seen = std::collections::BTreeSet::new();
            if !values
                .iter()
                .all(|v| seen.insert((v.as_f64().unwrap_or_default() + 0.0).to_bits()))
            {
                return Err(invalid(format!("vary の {name} に同じ値が2回あります")));
            }
            if names.contains(&name) {
                return Err(invalid(format!("vary に {name} が2回あります")));
            }
            names.push(name);
            total = total.saturating_mul(values.len());
            axes.push(values.clone());
        }
        if total > MAX_SWEEP_RUNS {
            return Err(QqlError::new(
                "QQL_TOO_LARGE",
                format!(
                    "vary の組み合わせが{total}通りで、sweep の上限の{MAX_SWEEP_RUNS}通りを超えます（第一段は行をメモリに持つため）"
                ),
            ));
        }
        // The rules, the names and the columns are those of the same query with two values
        // of each name: the checks of the synchronous query (a name no expression reads, a
        // rule that cannot be made) are made there.
        let mut reduced = query.clone();
        reduced["vary"] = Value::Array(
            axes_written
                .iter()
                .zip(&axes)
                .map(|(axis, values)| {
                    serde_json::json!({"name": axis["name"], "values": &values[..2]})
                })
                .collect(),
        );
        let shape = fx_trial_vary::compile(&reduced)?;
        let plan = SweepPlan {
            fingerprint: String::new(),
            shape,
            axes,
            total,
        };
        // Every corner: each name at its first and its last value.
        for corner in 0..(1usize << plan.axes.len()) {
            let chosen: Vec<Value> = plan
                .axes
                .iter()
                .enumerate()
                .map(|(axis, values)| {
                    if corner >> axis & 1 == 0 {
                        values[0].clone()
                    } else {
                        values[values.len() - 1].clone()
                    }
                })
                .collect();
            plan.shape.trial_of(&chosen)?;
        }
        let stamped = serde_json::json!({
            "rules": plan.shape.canonical,
            "values": plan.axes,
        });
        Ok(SweepPlan {
            fingerprint: crate::query::hex(&Sha256::digest(stamped.to_string().as_bytes())),
            ..plan
        })
    }

    /// The pair every run reads (the asset's pair of the first run).
    pub fn pair(&self) -> &'static str {
        self.shape.first.pair()
    }

    /// A digest of what the runs read of `view`: the 1-minute bars (every minute, BID and
    /// ASK) of the pair and of the pairs the expressions name, and Japan's calendar. The same
    /// digest means the same bars and days, however many times `view` was published in
    /// between (a publish of another pair's bars or of other series leaves it as it was), so a
    /// stopped sweep goes on over it. `None` when the runs read something else of the Data
    /// Plane (a policy rate, a swap, a report of the CFTC, bars of another kind): the caller
    /// then has no better stamp than the view's number.
    pub fn reads_digest(&self, view: &qrp_data::View) -> Option<String> {
        let first = &self.shape.first;
        if !first.reads_bars_and_calendar_only() {
            return None;
        }
        let mut pairs = first.pairs_read();
        if !pairs.contains(&first.pair()) {
            pairs.push(first.pair());
        }
        pairs.sort_unstable();
        let mut hash = Sha256::new();
        for pair in pairs {
            hash.update(b"bars\0");
            hash.update(pair.as_bytes());
            for chunk in view.fx_bars_m1(pair, 0, i64::MAX) {
                let columns = qrp_data::FxBarColumns::new(&chunk);
                hash.update(b"\0chunk");
                hash.update((columns.open_times.len() as u64).to_le_bytes());
                feed(
                    &mut hash,
                    columns.open_times.iter().map(|t| t.to_le_bytes()),
                );
                for side in columns.bid.iter().chain(&columns.ask) {
                    feed(&mut hash, side.iter().map(|v| v.to_bits().to_le_bytes()));
                }
            }
        }
        hash.update(b"calendar\0");
        for chunk in view.calendar(qrp_data::Date(i32::MIN), qrp_data::Date(i32::MAX)) {
            let columns = qrp_data::CalendarColumns::new(&chunk);
            feed(
                &mut hash,
                columns.session_dates.iter().map(|d| d.to_le_bytes()),
            );
            hash.update(columns.division);
        }
        Some(crate::query::hex(&hash.finalize()))
    }

    /// The query as every run reads it, with the rules written with the names (the
    /// canonical form of the query read with two values of each name).
    pub fn canonical(&self) -> &Value {
        &self.shape.canonical
    }

    /// How many runs.
    pub fn total(&self) -> usize {
        self.total
    }

    /// The columns of a row: the names, then what every run says.
    pub fn columns(&self) -> Vec<&str> {
        Rows::columns(&self.shape)
    }

    /// Names the sweep: the rules and the values of every name. The same sweep, the same
    /// string; what [`run`] checks before it goes on.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// The values of the `run`-th run (the later name turns faster).
    pub fn point(&self, run: usize) -> Vec<Value> {
        let mut rest = run;
        let mut picks = vec![0usize; self.axes.len()];
        for (axis, values) in self.axes.iter().enumerate().rev() {
            picks[axis] = rest % values.len();
            rest /= values.len();
        }
        picks
            .iter()
            .enumerate()
            .map(|(axis, pick)| self.axes[axis][*pick].clone())
            .collect()
    }

    /// The trials of the runs `from..to`, made to be run and dropped.
    fn block(&self, from: usize, to: usize) -> Result<Vec<(Vec<Value>, FxTrial)>, QqlError> {
        let points: Vec<Vec<Value>> = (from..to).map(|run| self.point(run)).collect();
        self.shape.block(0, &points)
    }
}

/// How a cell of a row was written, so that it is given back as it was.
const NULL: u8 = 0;
const WHOLE: u8 = 1;
const FRACTION: u8 = 2;

/// The rows of a sweep, packed: a row a run, in the order of the runs.
pub struct Table {
    fingerprint: String,
    stamp: String,
    width: usize,
    cells: Vec<f64>,
    marks: Vec<u8>,
    /// `asset`, `pair`, `pip_size` and `frame` of the first run, as the synchronous answer
    /// says them.
    alike: serde_json::Map<String, Value>,
}

impl Table {
    /// An empty table for `plan`. `stamp` is what makes two readings of the same bars the
    /// same: a sweep goes on only over the same stamp; while the table is empty, [`run`]
    /// takes the stamp of the data it reads.
    pub fn new(plan: &SweepPlan, stamp: &str) -> Table {
        Table {
            fingerprint: plan.fingerprint.clone(),
            stamp: stamp.to_owned(),
            width: plan.columns().len(),
            cells: Vec::new(),
            marks: Vec::new(),
            alike: serde_json::Map::new(),
        }
    }

    /// How many runs have their row (always the first so many runs).
    pub fn len(&self) -> usize {
        self.cells.len().checked_div(self.width).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// The stamp of the data the rows were read from.
    pub fn stamp(&self) -> &str {
        &self.stamp
    }

    /// What the table holds, in bytes (the cells and their marks).
    pub fn bytes(&self) -> usize {
        self.cells.len() * 8 + self.marks.len()
    }

    /// `asset`, `pair`, `pip_size` and `frame`, once the first run is in.
    pub fn alike(&self) -> &serde_json::Map<String, Value> {
        &self.alike
    }

    fn push(&mut self, row: &[Value]) -> Result<(), QqlError> {
        if row.len() != self.width {
            return Err(QqlError::new("QQL_INTERNAL", "sweep の行の幅が合わない"));
        }
        for cell in row {
            let (value, mark) = match cell {
                Value::Null => (f64::NAN, NULL),
                Value::Number(n) => match n.as_i64() {
                    Some(whole) if (whole as f64) as i64 == whole => (whole as f64, WHOLE),
                    _ => (
                        n.as_f64()
                            .ok_or_else(|| QqlError::new("QQL_INTERNAL", "sweep の数が読めない"))?,
                        FRACTION,
                    ),
                },
                _ => {
                    return Err(QqlError::new(
                        "QQL_INTERNAL",
                        "sweep の行に数でない値がある",
                    ));
                }
            };
            self.cells.push(value);
            self.marks.push(mark);
        }
        Ok(())
    }

    fn cell(&self, at: usize) -> Value {
        match self.marks[at] {
            NULL => Value::Null,
            WHOLE => Value::from(self.cells[at] as i64),
            _ => Number::from_f64(self.cells[at]).map_or(Value::Null, Value::Number),
        }
    }

    /// The row of the `run`-th run.
    pub fn row(&self, run: usize) -> Option<Vec<Value>> {
        (run < self.len()).then(|| {
            (run * self.width..(run + 1) * self.width)
                .map(|at| self.cell(at))
                .collect()
        })
    }

    /// A page of the rows: `limit` rows from the `offset`-th, in the order of the runs or
    /// ordered by the column `order_by` (`(column, descending)`: a cell that is null last in
    /// both directions; the same figure, the earlier run first, so that the pages do not
    /// move). The second part is the number of rows the page is taken from.
    pub fn page(
        &self,
        offset: usize,
        limit: usize,
        order_by: Option<(usize, bool)>,
    ) -> Result<(Vec<Vec<Value>>, usize), QqlError> {
        let total = self.len();
        let runs: Vec<usize> = match order_by {
            None => (offset.min(total)..total.min(offset.saturating_add(limit))).collect(),
            Some((column, descending)) => {
                if column >= self.width {
                    return Err(invalid("order_by の列がありません"));
                }
                let mut runs: Vec<usize> = (0..total).collect();
                let key = |run: usize| {
                    let at = run * self.width + column;
                    (self.marks[at] != NULL).then(|| self.cells[at])
                };
                runs.sort_by(|a, b| match (key(*a), key(*b)) {
                    (Some(x), Some(y)) => {
                        let order = x.total_cmp(&y);
                        let order = if descending { order.reverse() } else { order };
                        order.then(a.cmp(b))
                    }
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => a.cmp(b),
                });
                runs.into_iter().skip(offset).take(limit).collect()
            }
        };
        Ok((
            runs.into_iter().filter_map(|run| self.row(run)).collect(),
            total,
        ))
    }
}

/// Gives `hash` the 8-byte (or 4-byte) little-endian cells in order, a block at a time.
fn feed<const N: usize>(hash: &mut Sha256, cells: impl Iterator<Item = [u8; N]>) {
    let mut block = Vec::with_capacity(8192);
    for cell in cells {
        block.extend_from_slice(&cell);
        if block.len() >= 8192 - N {
            hash.update(&block);
            block.clear();
        }
    }
    hash.update(&block);
}

fn lock(table: &Mutex<Table>) -> std::sync::MutexGuard<'_, Table> {
    table.lock().unwrap_or_else(|e| e.into_inner())
}

/// What [`run`] works with besides the sweep and its table.
#[derive(Clone, Copy)]
pub struct Work<'a> {
    /// The bars the runs read.
    pub view: &'a qrp_data::View,
    /// What makes two readings of the bars the same (the table says it; a sweep goes on only
    /// over the same stamp).
    pub stamp: &'a str,
    /// The times of the highs and lows a run reads, where the Service keeps them.
    pub times: Option<Times<'a>>,
    /// Raised to stop: the runs not begun are not run.
    pub stop: &'a AtomicBool,
    /// How many runs a block is (0: [`BLOCK`]).
    pub block: usize,
}

/// How a [`run`] ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Every run has its row.
    Complete,
    /// `stop` was raised: the rows of the runs that finished are in the table.
    Cancelled,
}

/// Works the runs of `plan` that have no row yet, `block` runs at a time (at most
/// [`BLOCK`] when 0), and gives each block's rows to `table` as the block finishes;
/// `after_block` is told how many runs are done then. It begins at the table's next run, so
/// a table that holds the runs before is gone on (the runs are the same as one pass would
/// make: the table is refused when it is of another sweep or of other data).
///
/// When `stop` is raised the runs of the block that are not begun are not run, and the rows
/// of those that finished are kept (they are the first of the block: runs give their rows in
/// order).
pub fn run(
    plan: &SweepPlan,
    table: &Mutex<Table>,
    work: &Work<'_>,
    after_block: &mut dyn FnMut(usize),
) -> Result<Outcome, QqlError> {
    let Work {
        view,
        stamp,
        times,
        stop,
        block,
    } = *work;
    let block = if block == 0 { BLOCK } else { block };
    {
        let mut table = lock(table);
        if table.fingerprint != plan.fingerprint {
            return Err(QqlError::new(
                "QQL_SWEEP_MISMATCH",
                "この表は別の掃引（規則か値が違う）のものなので、続きは流せません",
            ));
        }
        if table.cells.is_empty() {
            // Nothing is read yet: the table is of the data it is first run over.
            table.stamp = stamp.to_owned();
        }
        if table.stamp != stamp {
            return Err(QqlError::new(
                "QQL_SWEEP_MISMATCH",
                "この表を作った時と読むデータが違う（データの印が違う）ので、続きは流せません",
            ));
        }
        if table.width != plan.columns().len() {
            return Err(QqlError::new("QQL_INTERNAL", "sweep の表の幅が合わない"));
        }
    }
    loop {
        let from = lock(table).len();
        if from >= plan.total {
            return Ok(Outcome::Complete);
        }
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(Outcome::Cancelled);
        }
        let to = plan.total.min(from + block);
        let made = plan.block(from, to)?;
        let trials: Vec<&FxTrial> = made.iter().map(|(_, trial)| trial).collect();
        let mut rows = Rows::default();
        let mut at = 0;
        let result = qrp_dsl::with_running_sums(true, || {
            briefs(
                view,
                &trials,
                trials.len(),
                false,
                times,
                Some(stop),
                &mut |one| {
                    rows.add(&plan.shape, &made[at].0, &one);
                    at += 1;
                },
            )
        });
        // The rows of the runs that finished are kept whatever ended the block.
        {
            let mut table = lock(table);
            if table.alike.is_empty() && !rows.is_empty() {
                // `asset`, `pair`, `pip_size`, `frame` come from the first run's result.
                table.alike = rows.alike().clone();
            }
            for row in rows.since(0) {
                let cells = row
                    .as_array()
                    .ok_or_else(|| QqlError::new("QQL_INTERNAL", "sweep の行が配列でない"))?;
                table.push(cells)?;
            }
            after_block(table.len());
        }
        match result {
            Ok(()) => {}
            // A stop that came as the last runs finished leaves every row: the sweep is complete.
            Err(error) if error.code == "QQL_CANCELLED" => {
                return Ok(if lock(table).len() >= plan.total {
                    Outcome::Complete
                } else {
                    Outcome::Cancelled
                });
            }
            Err(error) => return Err(error),
        }
    }
}
