//! Runs a [`Search`]: every DSL root is evaluated once over the period with the Preview
//! evaluator (`qrp_dsl::evaluate_many_unordered`, the derived store included), window by
//! window; the days are finalized in order once the sessions their measures read have been
//! evaluated, and each finalized day's rows go to the detail rows or the groups. Only the
//! window being evaluated and the days a measure still waits for are kept.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Instant;

use qrp_data::{
    CalendarColumns, ClassificationColumns, Date, DelistingColumns, DelistingGate, View, profile,
    schedule,
};
use qrp_dsl::{
    ChunkOutput, LaneOutput, Program, QualificationReason, Reason, Request, STATE_CELL_BYTES,
    Settings, Targets, WindowOutput, candidate_reason, evaluate_many_unordered,
    evaluate_many_unordered_alone, lane_states, lanes_alone, ordinary_stock,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::QqlError;
use crate::benchmark::{self, Benchmark, Levels};
use crate::exit;
use crate::expr::{Agg, Daily, GroupKey, Measure, RowExpr, Spread};
use crate::query::{Column, Root, Sample, Search, Table, UniverseKind};

/// The most groups a search keeps while it runs.
pub const MAX_GROUPS: usize = 100_000;

/// The most bytes a search is estimated to hold while it runs, besides the evaluation's
/// window (docs/spec/qql.md §4): the waiting days or the measures of the first pass, the
/// history the evaluation carries between windows, and the values the `median`s and
/// `quantile`s keep. A search estimated to hold more is refused
/// before it runs.
pub const HELD_BYTES: usize = 300_000_000;

/// Whether two row expressions are the same: the same one, or equal (a column, the common
/// case, without the whole comparison).
fn same(a: &RowExpr, b: &RowExpr) -> bool {
    match (a, b) {
        (RowExpr::Column(x), RowExpr::Column(y)) => x == y,
        (RowExpr::Column(_), _) | (_, RowExpr::Column(_)) => false,
        _ => std::ptr::eq(a, b) || a == b,
    }
}

/// A key part's value when it is unknown; sorts after every known value.
const NULL_KEY: i64 = i64::MAX;

/// The result of a search: the output columns and at most `limit` rows, and how many there
/// were in all.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Output {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    /// Rows (day × instrument) in the universe that passed `where`.
    pub total_rows: u64,
    /// Groups, for a grouped search.
    pub total_groups: Option<usize>,
    /// With a `part(...)` key: how many combinations of the other keys were tried.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tried: Option<usize>,
    /// With a `part(...)` key: how the order of the first aggregation in the learning part
    /// holds in the evaluation part.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub split: Option<Value>,
    /// Whether rows (or groups) beyond `limit` were left out.
    pub truncated: bool,
    /// The decision days of the period.
    pub sessions: Sessions,
    /// Sessions read before the first decision day as warm-up.
    pub warmup_sessions: usize,
    /// The day after which the evaluation started from the derived store's states.
    pub resumed_after: Option<Date>,
    /// The tables of `tables`, in their order (absent when the query has none).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tables: Vec<TableOutput>,
    /// The search a template is written as (absent for a `search`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expanded: Option<Value>,
    /// The saved Features the query calls, with the version each call resolved to (absent
    /// when it calls none).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<Value>,
    /// With `delisting_reason()`: the reasons its codes stand for (the code is the index).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub delisting_reasons: Vec<String>,
    /// With `entries`: for each Entry the query reads, how many universe rows were lit, not
    /// lit and unknown (they add up to the universe's rows), and how many lit rows were taken
    /// out because the Strategy buys nothing that day (`banned`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub entry_counts: Vec<Value>,
    /// With `codes`: those of them that are never an ordinary domestic stock in the data up
    /// to the last decision day (an ETF, a REIT, another product), so that no row of theirs
    /// can be in the universe (absent when there is none).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub codes_not_stocks: Vec<String>,
    /// With `exit_return`: what is told of an exit's branches that can never be taken, and of
    /// the positions whose snapshot was not known on the decision day (changes no value; absent
    /// when there is nothing to tell).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exit_notes: Vec<Value>,
}

/// The positions of one exit that a measure reads, bought, and those with each of its
/// snapshots unknown on the decision day: told in `exit_notes` where one is.
struct ExitSnapshots {
    /// The exit (index in `Search::exits`).
    exit: usize,
    bought: u64,
    unknown: Vec<u64>,
}

impl ExitSnapshots {
    /// One per exit that has snapshots and is read by a measure.
    fn of(search: &Search) -> Vec<ExitSnapshots> {
        let read = |k: usize| {
            search.measures.iter().any(|m| {
                matches!(
                    m,
                    Measure::Exit(i, _)
                        | Measure::ExitState(i, _)
                        | Measure::ExitPeak(i, _)
                        | Measure::ExitTrough(i, _) if *i == k
                )
            })
        };
        search
            .exits
            .iter()
            .enumerate()
            .filter(|(k, e)| !e.rule.snapshots().is_empty() && read(*k))
            .map(|(k, e)| ExitSnapshots {
                exit: k,
                bought: 0,
                unknown: vec![0; e.rule.snapshots().len()],
            })
            .collect()
    }
}

/// An Entry's rows in the universe, by what `entry_lit(name)` is on them.
#[derive(Clone, Copy, Default)]
struct EntryCount {
    lit: u64,
    not_lit: u64,
    unknown: u64,
    /// Of the not lit: the Entry's condition holds but a usable delisting notice or
    /// supervision bans the purchase that day.
    banned: u64,
}

/// One table of `tables`: its columns, at most its `limit` rows, and how many groups there
/// were in all.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct TableOutput {
    pub name: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub total_groups: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tried: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub split: Option<Value>,
    pub truncated: bool,
}

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Sessions {
    pub first: Date,
    pub last: Date,
    pub count: usize,
}

fn unavailable(message: impl Into<String>) -> QqlError {
    QqlError::new("QQL_INTERNAL", message)
}

/// The observed market days of the calendar up to the last priced day.
pub(crate) fn calendar_sessions(view: &View) -> Vec<Date> {
    let Some(last) = view.daily_market_coverage().map(|c| c.last) else {
        return Vec::new();
    };
    let mut sessions = Vec::new();
    for chunk in &view.calendar(Date(i32::MIN), last) {
        let columns = CalendarColumns::new(chunk);
        sessions.extend(
            columns
                .session_dates
                .iter()
                .zip(columns.division.iter())
                .filter(|(_, division)| matches!(**division, 1 | 2))
                .map(|(d, _)| Date(*d)),
        );
    }
    sessions.sort();
    sessions.dedup();
    sessions
}

/// One root's values of the window being evaluated, as the days read them: lane `j`'s value
/// of the window's day `t` is `rows[t][j]`.
struct WindowBuffer {
    first_day: usize,
    lanes_seen: usize,
    rows: Vec<Vec<f64>>,
}

impl WindowBuffer {
    /// Takes `count` lanes' values (lane after lane) from the lane at `position`. The evaluator
    /// hands a few lanes at a time, so each day's row gets a run of neighbouring values.
    fn put(
        &mut self,
        lanes: usize,
        position: usize,
        first_day: usize,
        values: &[f64],
        count: usize,
    ) {
        let days = values.len() / count.max(1);
        if self.first_day != first_day || self.rows.len() != days {
            self.first_day = first_day;
            self.lanes_seen = 0;
            self.rows = (0..days).map(|_| Vec::with_capacity(lanes)).collect();
        }
        // Lane after lane: a day's row gets neighbouring lanes' values one after another, so
        // the rows' ends stay in the nearest cache while a chunk is taken.
        for (l, lane) in values.chunks_exact(days.max(1)).enumerate() {
            let at = position + l;
            for (row, value) in self.rows.iter_mut().zip(lane) {
                if row.len() == at {
                    // The lanes mostly come in order: the row grows by them.
                    row.push(*value);
                } else {
                    // A lane that comes early leaves the ones before it unknown until they
                    // come.
                    if row.len() < at {
                        row.resize(at + 1, f64::NAN);
                    }
                    row[at] = *value;
                }
            }
        }
        self.lanes_seen += count;
    }
}

/// The days [`window_days`] reads out of a window's universe at a time: neighbouring days of
/// an instrument share a cache line.
const DAY_BLOCK: usize = 8;

/// The instruments [`window_days`] reads those days of at a time: their cache lines stay in
/// the nearest cache while each of the days is read.
const LANE_BLOCK: usize = 64;

/// The bits of the value of a cell that could not be computed (a reason other than missing
/// input: `ZERO_DENOMINATOR`, `ZERO_STANDARD_DEVIATION`, …; docs/spec/strategy.md 4.3): a NaN
/// with a payload, which every other use of an unknown value reads as the NaN it is.
const FAILED_BITS: u64 = 0x7FF8_0000_0000_0001;

/// Whether `value` is the value of a cell that could not be computed ([`FAILED_BITS`]), as
/// against one unknown for missing input (a plain NaN).
pub(crate) fn is_failed(value: f64) -> bool {
    value.to_bits() == FAILED_BITS
}

/// `values` with the cells that could not be computed marked ([`is_failed`]); the same
/// slice when there are none.
fn failed_marked<'a>(values: &'a [f64], reasons: &[Option<Reason>]) -> std::borrow::Cow<'a, [f64]> {
    let failed =
        |reason: &Option<Reason>| reason.is_some_and(|r| !qrp_strategy::carried_as_null(r));
    if values.len() != reasons.len() || !reasons.iter().any(failed) {
        return std::borrow::Cow::Borrowed(values);
    }
    std::borrow::Cow::Owned(
        values
            .iter()
            .zip(reasons)
            .map(|(v, r)| {
                if v.is_nan() && failed(r) {
                    f64::from_bits(FAILED_BITS)
                } else {
                    *v
                }
            })
            .collect(),
    )
}

/// One evaluated day: every root's values (per instrument, or the market's one value) and
/// the universe.
pub(crate) struct Day {
    pub(crate) date: Date,
    pub(crate) values: Vec<Vec<f64>>,
    pub(crate) universe: Vec<QualificationReason>,
}

/// The bytes one root adds to an instrument-session of a window: the evaluator's output
/// lane and the search's copy of it until every root of the window is out.
const ROOT_BYTES_PER_CELL: usize = 16;

/// Runs `search` over `view`. The window budget of the evaluation is the view's, shrunk by
/// the search's roots so that the window's columns and their copies stay within it
/// ([`qrp_data::WINDOW_BYTES_PER_CELL`] per instrument-session for the evaluation, plus
/// [`ROOT_BYTES_PER_CELL`] per root); the view's budget is restored afterwards.
pub fn run(
    view: &mut View,
    settings: Option<&Settings>,
    search: &Search,
) -> Result<Output, QqlError> {
    run_with(view, settings, search, Passes::Auto, Share::Auto)
}

/// How [`run_with`] computes the measures of a search with a horizon.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Passes {
    /// In a pass of their own when that is estimated to keep less (`run`).
    Auto,
    /// With the rows, each decision day waiting for the horizon's sessions.
    One,
    /// In a pass of their own, before the rows'.
    Two,
}

/// How [`run_with`] keeps the values of the `median`s and `quantile`s that two or more
/// aggregations read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Share {
    /// Once for all the tables only when each group's own would hold more than
    /// [`HELD_BYTES`] (`run`).
    Auto,
    /// In each group, per aggregation.
    Never,
    /// Once for all the tables.
    Always,
}

/// What a `search` would cost, without running it (docs/spec/qql.md §2.9, `explain`): the
/// decision days, the instruments, the universe's rows, the most groups of each table, the
/// values it would hold while it runs against the limit it is refused at. Nothing is
/// evaluated and nothing is written. There is no estimate of the time: it is not known
/// from these numbers.
pub fn explain_search(
    view: &View,
    settings: Option<&Settings>,
    search: &Search,
) -> Result<Value, QqlError> {
    if search.universe == UniverseKind::InBudget && settings.is_none() {
        return Err(QqlError::new(
            "SETTINGS_REQUIRED",
            "universe \"in_budget\" には買付対象の条件（Settings）が必要です",
        ));
    }
    let calendar = calendar_sessions(view);
    let first = calendar.partition_point(|d| *d < search.from);
    let end = calendar.partition_point(|d| *d <= search.to);
    if first >= end {
        return Err(QqlError::new(
            "INVALID_RANGE",
            "期間に価格のある観測市場日がありません",
        ));
    }
    let ids: Vec<&str> = view.instrument_ids().collect();
    let pipeline = Pipeline::new(
        search,
        &ids,
        settings.copied(),
        end - 1 - first,
        first,
        None,
    );
    let read = measured_first(search, ids.len(), end - first);
    let sessions = &calendar[first..end];
    let rows = universe_rows(view, sessions);
    let histories = Histories::new(search, ids.len(), read.as_deref());
    let held = held_bytes(
        search,
        &pipeline,
        read.as_deref(),
        &histories,
        rows,
        sessions,
    );
    let tables: Vec<Value> = search
        .tables
        .iter()
        .map(|t| {
            let groups = if t.grouped() {
                json!(group_bound(t, &search.by, sessions, ids.len()))
            } else {
                Value::Null
            };
            json!({
                "name": t.name,
                "group_by": t.key_names,
                "agg": t.agg_names,
                "limit": t.limit,
                "offset": t.offset,
                "groups_at_most": groups,
            })
        })
        .collect();
    let refusal = (held.total() > HELD_BYTES).then(|| {
        json!({"code": "QQL_TOO_LARGE", "message": format!(
            "流す間に約{}MBの値を持つ見込みで、上限の{}MBを超えます（{}）",
            held.total() / 1_000_000,
            HELD_BYTES / 1_000_000,
            held.describe()
        )})
    });
    Ok(json!({
        "kind": "search",
        "decision_days": sessions.len(),
        "from": sessions[0].to_string(),
        "to": sessions[sessions.len() - 1].to_string(),
        "instruments": ids.len(),
        "universe_rows": rows,
        "expressions": search.roots.len(),
        "horizon": search.horizon(),
        "measures_first": read.is_some(),
        "tables": tables,
        "max_groups": MAX_GROUPS,
        "held_mb": held.total() / 1_000_000,
        "held_limit_mb": HELD_BYTES / 1_000_000,
        "refused": refusal,
    }))
}

/// [`run`] with the measures computed as `passes` says and the values kept as `share` says
/// (the same output either way).
pub fn run_with(
    view: &mut View,
    settings: Option<&Settings>,
    search: &Search,
    passes: Passes,
    share: Share,
) -> Result<Output, QqlError> {
    let benchmarks: Vec<Benchmark> = search
        .measures
        .iter()
        .filter_map(|m| match m {
            Measure::Benchmark(b, _) => Some(*b),
            _ => None,
        })
        .collect();
    if settings.is_none() && benchmarks.iter().any(|b| b.needs_settings()) {
        return Err(QqlError::new(
            "SETTINGS_REQUIRED",
            "budget_return・budget_capw_return には買付対象の条件（Settings）が必要です",
        ));
    }
    let levels = if benchmarks.is_empty() {
        None
    } else {
        Some(benchmark::levels(view, settings, search.restriction())?)
    };
    let roots = search.roots.iter().filter(|r| r.instrument).count();
    qrp_data::with_window_bytes(scaled_budget(view.window_bytes(), roots), || {
        run_within(view, settings, search, levels.as_ref(), passes, share)
    })
}

/// Those of `codes` (instrument ids of the view) that no classification row up to `last`
/// makes an ordinary domestic stock ([`ordinary_stock`]): the universe never holds them.
fn not_stocks(view: &View, codes: &[String], last: Date) -> Vec<String> {
    let ids: Vec<&str> = codes.iter().map(String::as_str).collect();
    let classification = view.classification(&ids, Date(i32::MIN), last);
    let mut out = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        let stock = classification.chunks(i).any(|chunk| {
            let columns = ClassificationColumns::new(&chunk);
            (0..chunk.len()).any(|row| {
                columns
                    .code
                    .get(row)
                    .is_some_and(|code| ordinary_stock(id, code, columns.product_category.get(row)))
            })
        });
        if !stock {
            out.push((*id).to_owned());
        }
    }
    out
}

/// The window budget for an evaluation of `roots` instrument roots whose values are copied
/// until the window is out: `budget` shrunk so that the copies fit in it (see [`run`]).
pub(crate) fn scaled_budget(budget: usize, roots: usize) -> usize {
    let per_cell = qrp_data::WINDOW_BYTES_PER_CELL;
    let scaled =
        budget as u128 * per_cell as u128 / (per_cell + ROOT_BYTES_PER_CELL * roots) as u128;
    (scaled as usize).max(1)
}

fn run_within(
    view: &View,
    settings: Option<&Settings>,
    search: &Search,
    levels: Option<&Levels>,
    passes: Passes,
    share: Share,
) -> Result<Output, QqlError> {
    let settings = match (search.universe, settings) {
        (UniverseKind::InBudget, None) => {
            return Err(QqlError::new(
                "SETTINGS_REQUIRED",
                "universe \"in_budget\" には買付対象の条件（Settings）が必要です",
            ));
        }
        (_, settings) => settings.copied(),
    };
    let calendar = calendar_sessions(view);
    let first = calendar.partition_point(|d| *d < search.from);
    let end = calendar.partition_point(|d| *d <= search.to);
    if first >= end {
        return Err(QqlError::new(
            "INVALID_RANGE",
            "期間に価格のある観測市場日がありません",
        ));
    }
    // A day of `dates` that is not a decision day would keep no row without saying why.
    if let Some(dates) = &search.dates {
        let sessions = &calendar[first..end];
        let closed: Vec<String> = dates
            .iter()
            .filter(|d| sessions.binary_search(d).is_err())
            .map(Date::to_string)
            .collect();
        if !closed.is_empty() {
            return Err(QqlError::new(
                "QQL_UNKNOWN_DATE",
                format!(
                    "dates の{}件は判断日（価格のある観測市場日）ではありません（休場日か、価格のある最後の日より後）: {}",
                    closed.len(),
                    closed[..closed.len().min(10)].join(", ")
                ),
            ));
        }
    }
    let last_row = end - 1 - first;
    // The measures read up to `horizon` sessions after the last decision day.
    let eval_last = (end - 1 + search.horizon()).min(calendar.len() - 1);
    let ids: Vec<&str> = view.instrument_ids().collect();
    let mut pipeline = Pipeline::new(search, &ids, settings, last_row, first, levels);
    if search
        .tables
        .iter()
        .any(|t| t.keys.contains(&GroupKey::FillWeekday))
    {
        pipeline.calendar.clone_from(&calendar);
    }
    if search.measures.iter().any(Measure::reads_delisting) {
        pipeline.delisting = Some(delisting_info(view, &ids, &calendar));
    }
    if search.universe == UniverseKind::InBudget || !search.entry_roots.is_empty() {
        pipeline.gate = DelistingGate::new(view, &ids);
    }
    if !search.exits.is_empty() {
        pipeline.exit_gate = DelistingGate::new(view, &ids);
    }
    let mut codes_not_stocks = Vec::new();
    if let Some(codes) = &search.codes {
        let known: std::collections::HashSet<&str> = ids.iter().copied().collect();
        let missing: Vec<&str> = codes
            .iter()
            .map(String::as_str)
            .filter(|c| !known.contains(c))
            .collect();
        if !missing.is_empty() {
            return Err(QqlError::new(
                "QQL_UNKNOWN_CODE",
                format!(
                    "codes の{}件はデータにない銘柄です: {}",
                    missing.len(),
                    missing
                        .iter()
                        .take(10)
                        .copied()
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
        pipeline.chosen = Some(
            ids.iter()
                .map(|i| codes.binary_search_by(|c| c.as_str().cmp(i)).is_ok())
                .collect(),
        );
        codes_not_stocks = not_stocks(view, codes, calendar[end - 1]);
    }
    if search.high.is_some() || search.low.is_some() {
        pipeline.last_trades = last_trades(view, ids.len());
    }
    if !search.exits.is_empty() {
        pipeline.market_days = Some(view.market_days());
    }
    let read = match passes {
        Passes::Auto => measured_first(search, ids.len(), end - first),
        Passes::One => None,
        Passes::Two => (search.horizon() > 0).then(|| measures_read(search)),
    };
    let rows = universe_rows(view, &calendar[first..end]);
    let sessions = &calendar[first..end];
    let histories = Histories::new(search, ids.len(), read.as_deref());
    let mut held = held_bytes(
        search,
        &pipeline,
        read.as_deref(),
        &histories,
        rows,
        sessions,
    );
    // The values once for all the tables only when each group's own would be too many.
    if share == Share::Always || (share == Share::Auto && held.total() > HELD_BYTES) {
        pipeline.share();
        held = held_bytes(
            search,
            &pipeline,
            read.as_deref(),
            &histories,
            rows,
            sessions,
        );
    }
    if held.total() > HELD_BYTES {
        return Err(QqlError::new(
            "QQL_TOO_LARGE",
            format!(
                "この検索は、流す間に約{}MBの値を持つ見込みで、上限の{}MBを超えます（{}）。quantile・median の数か、表の数か、期間を減らしてください",
                held.total() / 1_000_000,
                HELD_BYTES / 1_000_000,
                held.describe()
            ),
        ));
    }
    pipeline.store.reserve(rows);
    for sink in &mut pipeline.sinks {
        if let Sink::Grouped {
            stored: Some(stored),
            ..
        } = sink
        {
            stored.reserve(rows);
        }
    }
    let evaluation = match read {
        // The measures first, from the roots they read, then every root up to the last
        // decision day, each day aggregated as it comes.
        Some(read) => {
            pipeline.mode = Mode::Measure(VecDeque::new());
            stream(
                view,
                &search.roots,
                Some(&read),
                calendar[first],
                calendar[eval_last],
                |day| pipeline.push(day),
            )?;
            pipeline.finish()?;
            let Mode::Measure(measured) = std::mem::replace(&mut pipeline.mode, Mode::Single)
            else {
                unreachable!("the measures' pass")
            };
            pipeline.mode = Mode::Aggregate(measured);
            pipeline.days.clear();
            pipeline.base = 0;
            stream(
                view,
                &search.roots,
                None,
                calendar[first],
                calendar[end - 1],
                |day| pipeline.push(day),
            )?
        }
        None => stream(
            view,
            &search.roots,
            None,
            calendar[first],
            calendar[eval_last],
            |day| pipeline.push(day),
        )?,
    };
    pipeline.finish()?;
    let sessions = Sessions {
        first: calendar[first],
        last: calendar[end - 1],
        count: end - first,
    };
    let mut sinks = std::mem::take(&mut pipeline.sinks)
        .into_iter()
        .zip(&search.tables);
    let (sink, table) = sinks.next().expect("the query's own table");
    let mut sink = sink;
    let mut store = std::mem::take(&mut pipeline.store);
    let group_keys = &evaluation.keys;
    // The estimate counted a `sector(g)` key as [`SECTOR_KEYS`] values.
    let sector = search
        .tables
        .iter()
        .flat_map(|t| &t.keys)
        .chain(search.by.iter().flatten());
    if sector.clone().any(|k| matches!(k, GroupKey::Sector(_))) && group_keys.len() >= SECTOR_KEYS {
        return Err(QqlError::new(
            "QQL_INTERNAL",
            format!(
                "業種コードが{}種類あり、見積もりの上限（{}種類）を超えました: {}",
                group_keys.len(),
                SECTOR_KEYS - 1,
                group_keys.join(", ")
            ),
        ));
    }
    let mut output = sink.output(search, table, &ids, group_keys, &mut store);
    output.tables = sinks
        .map(|(mut sink, table)| {
            let out = sink.output(search, table, &ids, group_keys, &mut store);
            TableOutput {
                name: table.name.clone(),
                columns: out.columns,
                rows: out.rows,
                total_groups: out.total_groups,
                tried: out.tried,
                split: out.split,
                truncated: out.truncated,
            }
        })
        .collect();
    output.sessions = sessions;
    output.warmup_sessions = evaluation.warmup_sessions;
    output.resumed_after = evaluation.resumed_after;
    output.expanded = search.expanded.clone();
    output.features = search.features.clone();
    if search.measures.contains(&Measure::DelistingReason)
        && let Some(info) = &pipeline.delisting
    {
        output.delisting_reasons = info.reasons.clone();
    }
    output.codes_not_stocks = codes_not_stocks;
    output.exit_notes = search.exit_notes.clone();
    for counted in &pipeline.exit_snapshots {
        let exit = &search.exits[counted.exit];
        for (snapshot, &unknown) in exit.rule.snapshots().iter().zip(&counted.unknown) {
            if unknown > 0 {
                output.exit_notes.push(crate::exit_notes::unknown_snapshot(
                    &exit.name,
                    &snapshot.name,
                    counted.bought,
                    unknown,
                ));
            }
        }
    }
    for (k, counts) in pipeline.exit_delisting.iter().enumerate() {
        output.exit_notes.extend(crate::exit_notes::left_rows(
            &search.exits[k].name,
            counts.bought,
            &counts.left,
        ));
    }
    output.entry_counts = search
        .entry_roots
        .iter()
        .zip(&pipeline.entry_counts)
        .map(|((name, _), c)| {
            json!({
                "name": name,
                "lit": c.lit,
                "not_lit": c.not_lit,
                "unknown": c.unknown,
                "banned": c.banned,
            })
        })
        .collect();
    Ok(output)
}

/// One instrument's delisting, from its `delisting_notices` rows.
#[derive(Clone, Copy)]
struct Notice {
    delisting_date: Option<i32>,
    announced_on: Option<i32>,
    /// An index of [`DelistingInfo::reasons`].
    reason: Option<usize>,
}

/// What the delisting measures read (docs/spec/qql.md 2.1): they look ahead, so they read
/// every row of `delisting_notices` whenever it became usable.
struct DelistingInfo {
    /// Per instrument (the order of `ids`); `None` without a row.
    notices: Vec<Option<Notice>>,
    /// The observed market days.
    calendar: Vec<Date>,
    /// The last day the JPX list of delistings was fetched (`delisting_fetches`).
    last_fetch: Option<i32>,
    /// The distinct reasons, sorted.
    reasons: Vec<String>,
}

fn delisting_info(view: &View, ids: &[&str], calendar: &[Date]) -> DelistingInfo {
    let selection = view.delisting_notices(ids, Date(i32::MIN), Date(i32::MAX));
    // (usable_from, delisting day, announced on, reason) of every row, per instrument.
    type Row = (i32, Option<i32>, Option<i32>, Option<String>);
    let mut rows: Vec<Vec<Row>> = Vec::with_capacity(ids.len());
    for i in 0..ids.len() {
        let mut own = Vec::new();
        for chunk in &selection.to_vec(i) {
            let columns = DelistingColumns::new(chunk);
            for (row, usable_from) in columns.usable_from.iter().enumerate() {
                own.push((
                    *usable_from,
                    columns.delisting_date(row),
                    columns.announced_on(row),
                    columns.reason.get(row).map(str::to_owned),
                ));
            }
        }
        own.sort_by_key(|r| r.0);
        rows.push(own);
    }
    let mut reasons: Vec<String> = rows.iter().flatten().filter_map(|r| r.3.clone()).collect();
    reasons.sort();
    reasons.dedup();
    let notices = rows
        .iter()
        .map(|own| {
            // The first row that has the delisting day gives it and its reason; the decision
            // day is the first one any row has.
            let with_date = own.iter().find(|r| r.1.is_some());
            let reason = with_date
                .and_then(|r| r.3.as_ref())
                .or_else(|| own.iter().find_map(|r| r.3.as_ref()))
                .and_then(|text| reasons.binary_search(text).ok());
            (!own.is_empty()).then(|| Notice {
                delisting_date: with_date.and_then(|r| r.1),
                announced_on: own.iter().find_map(|r| r.2),
                reason,
            })
        })
        .collect();
    let last_fetch = view
        .delisting_fetches(Date(i32::MIN), Date(i32::MAX))
        .into_iter()
        .filter(|(_, list_rows, _)| list_rows.is_some())
        .map(|(date, _, _)| date.0)
        .max();
    DelistingInfo {
        notices,
        calendar: calendar.to_vec(),
        last_fetch,
        reasons,
    }
}

impl DelistingInfo {
    /// The delisting measure `m` on the decision day at calendar index `at`, for every
    /// instrument of the universe.
    #[inline(never)]
    fn measure(&self, m: &Measure, at: usize, in_universe: &[bool]) -> Vec<f64> {
        let day = self.calendar[at].0;
        let last = self.calendar.last().map_or(i32::MIN, |d| d.0);
        // The sessions after the decision day up to `date`, when it is one the calendar reaches.
        let sessions_to = |date: i32| {
            (date > day && date <= last)
                .then(|| self.calendar.partition_point(|s| s.0 <= date) - at - 1)
        };
        in_universe
            .iter()
            .zip(&self.notices)
            .map(|(&inside, notice)| {
                if !inside {
                    return f64::NAN;
                }
                let known = |v: Option<f64>| v.unwrap_or(f64::NAN);
                // An instrument with no notice has no delisting day: it did not delist when
                // the list was fetched after the window.
                let delisting_date = notice.and_then(|n| n.delisting_date);
                match m {
                    Measure::DelistingDays => {
                        known(delisting_date.and_then(sessions_to).map(|n| n as f64))
                    }
                    Measure::DelistingCalendarDays => known(
                        delisting_date
                            .filter(|d| *d > day)
                            .map(|d| f64::from(d - day)),
                    ),
                    Measure::DelistedWithin(h) => {
                        let Some(end) = self.calendar.get(at + h).map(|d| d.0) else {
                            return f64::NAN;
                        };
                        if delisting_date.is_some_and(|d| d > day && d <= end) {
                            1.0
                        } else if self.last_fetch.is_some_and(|f| f >= end) {
                            0.0
                        } else {
                            f64::NAN
                        }
                    }
                    Measure::DelistingReason => {
                        known(notice.and_then(|n| n.reason).map(|r| r as f64))
                    }
                    Measure::AnnouncedBefore => known(
                        notice
                            .and_then(|n| n.announced_on)
                            .map(|a| f64::from(u8::from(day >= a))),
                    ),
                    _ => f64::NAN,
                }
            })
            .collect()
    }
}

thread_local! {
    /// How many times [`stream`] (an evaluation of the roots over the whole period) was started
    /// on this thread, for the test that a `top_k` with seeds evaluates once.
    static PASSES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The evaluation passes started on the calling thread so far (see `PASSES`).
#[doc(hidden)]
pub fn evaluation_passes_on_this_thread() -> u64 {
    PASSES.with(std::cell::Cell::get)
}

/// Evaluates `roots` (only those of `only` when given; the others' values are then empty)
/// over every instrument from `from` to `to` (window by window, the derived store included)
/// and hands each evaluated day to `on_day`, in order.
pub(crate) fn stream(
    view: &View,
    roots: &[Root],
    only: Option<&[usize]>,
    from: Date,
    to: Date,
    mut on_day: impl FnMut(Day) -> Result<(), QqlError>,
) -> Result<qrp_dsl::Evaluation, QqlError> {
    let Some(only) = only else {
        return stream_all(view, roots.iter(), None, from, to, on_day);
    };
    let count = roots.len();
    stream_all(
        view,
        only.iter().map(|&k| &roots[k]),
        None,
        from,
        to,
        |day| {
            let mut values = vec![Vec::new(); count];
            for (&k, v) in only.iter().zip(day.values) {
                values[k] = v;
            }
            on_day(Day { values, ..day })
        },
    )
}

/// [`stream`] of every root over the instrument `id` only (the values are those of the
/// instrument in a [`stream`] of every instrument): each [`Day`] has one value per root and
/// one universe entry, the instrument's. Roots that read no other instrument,
/// which is then not read at all; otherwise the cross-sectional nodes (`rank` and the like)
/// are still computed over every instrument, and the rest of the roots for `id` alone. An `id`
/// the view does not have is an error.
pub(crate) fn stream_instrument(
    view: &View,
    roots: &[Root],
    id: &str,
    from: Date,
    to: Date,
    on_day: impl FnMut(Day) -> Result<(), QqlError>,
) -> Result<qrp_dsl::Evaluation, QqlError> {
    stream_all(view, roots.iter(), Some(id), from, to, on_day)
}

/// [`stream`] of every root of `roots`; with `target`, of that instrument only ([`Day`]s then
/// hold one value per root and one universe entry).
fn stream_all<'r>(
    view: &View,
    roots: impl Iterator<Item = &'r Root> + Clone,
    target: Option<&str>,
    from: Date,
    to: Date,
    mut on_day: impl FnMut(Day) -> Result<(), QqlError>,
) -> Result<qrp_dsl::Evaluation, QqlError> {
    PASSES.with(|passes| passes.set(passes.get() + 1));
    let total = view.instrument_ids().count();
    let n = if target.is_some() { 1 } else { total };
    // The target's place among the view's instruments (the universe has all of them unless the
    // roots are evaluated for it alone).
    let watched = match target {
        Some(id) => Some(
            view.instrument_ids()
                .position(|x| x == id)
                .ok_or_else(|| unavailable(format!("the instrument `{id}` is not in the view")))?,
        ),
        None => None,
    };
    let lanes: Vec<usize> = roots
        .clone()
        .map(|r| if r.instrument { n } else { 1 })
        .collect();
    let buffers: Vec<Mutex<WindowBuffer>> = lanes
        .iter()
        .map(|_| {
            Mutex::new(WindowBuffer {
                first_day: usize::MAX,
                lanes_seen: 0,
                rows: Vec::new(),
            })
        })
        .collect();
    let put = |k: usize, position: usize, first_day: usize, values: &[f64], count: usize| {
        buffers[k]
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .put(lanes[k], position, first_day, values, count);
    };
    let dsl_roots: Vec<qrp_dsl::Root<'_>> = roots
        .map(|r| qrp_dsl::Root {
            program: &r.program,
            primary_admission: r.primary_admission,
        })
        .collect();
    // Roots that compute the same series are output once, under the first of them.
    let same_as = qrp_dsl::same_outputs(&dsl_roots);
    let request = Request {
        from,
        to,
        targets: match target {
            Some(id) => Targets::Instruments(vec![id.to_owned()]),
            None => Targets::Every,
        },
        primary_admission: true,
    };
    let mut failure: Option<QqlError> = None;
    let sink = |k, lane: LaneOutput<'_>| {
        let values = failed_marked(lane.values, lane.reasons);
        put(k, lane.position, lane.first_day, &values, 1)
    };
    let chunks = |k, chunk: ChunkOutput<'_>| {
        let values = failed_marked(chunk.values, chunk.reasons);
        put(k, chunk.position, chunk.first_day, &values, chunk.lanes)
    };
    // The roots of one instrument that read no other are evaluated for it alone (the universe
    // then holds it only); the others with the universe of every instrument.
    let alone = target.is_some() && lanes_alone(&dsl_roots);
    let universe = match (alone, watched) {
        (false, Some(watched)) => Universe::Of(total, watched),
        (true, _) => Universe::Alone,
        (false, None) => Universe::Every(total),
    };
    let on_window = |window: &WindowOutput<'_>| {
        if failure.is_none()
            && let Err(error) =
                window_days(window, &buffers, &same_as, &lanes, universe, &mut on_day)
        {
            failure = Some(error);
        }
    };
    let (evaluation, _) = if alone {
        evaluate_many_unordered_alone(&dsl_roots, view, &request, sink, &chunks, on_window)
    } else {
        evaluate_many_unordered(&dsl_roots, view, &request, sink, &chunks, on_window)
    }
    .map_err(QqlError::from_eval)?;
    match failure {
        Some(error) => Err(error),
        None => Ok(evaluation),
    }
}

/// The instruments the universe of an evaluated window holds, and which of them [`Day`]s keep.
#[derive(Clone, Copy)]
enum Universe {
    /// The one instrument that was evaluated alone.
    Alone,
    /// Every instrument (of this many).
    Every(usize),
    /// Every instrument (of this many), of which the one at this place is followed.
    Of(usize, usize),
}

/// The days of an evaluated window, from the roots' buffers and the universe.
fn window_days(
    window: &WindowOutput<'_>,
    buffers: &[Mutex<WindowBuffer>],
    same_as: &[usize],
    lanes: &[usize],
    expected: Universe,
    on_day: &mut impl FnMut(Day) -> Result<(), QqlError>,
) -> Result<(), QqlError> {
    let days = window.sessions.len();
    if days == 0 {
        return Ok(());
    }
    let universe = window
        .universe
        .ok_or_else(|| unavailable("the evaluation gave no universe"))?;
    let (held_instruments, watched) = match expected {
        Universe::Alone => (1, Some(0)),
        Universe::Every(n) => (n, None),
        Universe::Of(n, watched) => (n, Some(watched)),
    };
    if universe.instruments() != held_instruments {
        return Err(unavailable(
            "the universe does not hold the instruments that were asked for",
        ));
    }
    let offset = universe
        .sessions()
        .binary_search(&window.sessions[0])
        .map_err(|_| unavailable("the universe does not hold the window's days"))?;
    // Each root's rows of the window, taken out of its buffer (roots with the same output
    // share the first one's).
    let mut held: Vec<std::vec::IntoIter<Vec<f64>>> = Vec::with_capacity(buffers.len());
    let mut place = vec![usize::MAX; buffers.len()];
    for (k, buffer) in buffers.iter().enumerate() {
        if same_as[k] != k {
            continue;
        }
        let mut buffer = buffer.lock().unwrap_or_else(|e| e.into_inner());
        if buffer.first_day != window.first_day
            || buffer.rows.len() != days
            || buffer.lanes_seen != lanes[k]
            || buffer.rows.iter().any(|row| row.len() != lanes[k])
        {
            return Err(unavailable(format!(
                "root {k} of the window at day {} was not output in full",
                window.first_day
            )));
        }
        buffer.first_day = usize::MAX;
        place[k] = held.len();
        held.push(std::mem::take(&mut buffer.rows).into_iter());
    }
    // The universe holds instrument after instrument, and a day reads across them. Taken a
    // few days at a time, each instrument is read in runs of neighbouring days (one cache
    // line) instead of one per day.
    let mut first = 0;
    while first < days {
        let block = (days - first).min(DAY_BLOCK);
        let rows = match watched {
            Some(i) => i..i + 1,
            None => 0..held_instruments,
        };
        let mut universes: Vec<Vec<QualificationReason>> =
            (0..block).map(|_| Vec::with_capacity(rows.len())).collect();
        let mut from = rows.start;
        while from < rows.end {
            let to = (from + LANE_BLOCK).min(rows.end);
            for (t, of_day) in universes.iter_mut().enumerate() {
                let at = offset + first + t;
                of_day.extend((from..to).map(|i| universe.row(i)[at]));
            }
            from = to;
        }
        for (t, universe) in universes.into_iter().enumerate() {
            let mut values: Vec<Vec<f64>> = Vec::with_capacity(lanes.len());
            for k in 0..lanes.len() {
                let first_of = same_as[k];
                let row = if first_of == k {
                    held[place[k]].next()
                } else {
                    values.get(first_of).cloned()
                };
                values.push(row.ok_or_else(|| {
                    unavailable(format!("root {k} of the window has no values for a day"))
                })?);
            }
            on_day(Day {
                date: Date(window.sessions[first + t]),
                values,
                universe,
            })?;
        }
        first += block;
    }
    Ok(())
}

/// How a [`Pipeline`] computes the measures.
enum Mode {
    /// With the rows, the decision day waiting for the measures' sessions.
    Single,
    /// Only the measures (the first of two passes), kept by decision day.
    Measure(VecDeque<Measured>),
    /// The rows of each day with its measures from the first pass, as the day comes.
    Aggregate(VecDeque<Measured>),
}

/// A decision day's measures for the rows read (`values[m][j]` of instrument `rows[j]`).
struct Measured {
    rows: Vec<u32>,
    values: Vec<Vec<f64>>,
}

impl Measured {
    fn sparse(rows: Vec<u32>, measures: &[Vec<f64>]) -> Measured {
        let values = measures
            .iter()
            .map(|m| rows.iter().map(|&i| m[i as usize]).collect())
            .collect();
        Measured { rows, values }
    }

    /// Per instrument (of `n`), unknown but for the rows.
    fn dense(self, n: usize) -> Vec<Vec<f64>> {
        self.values
            .into_iter()
            .map(|values| {
                let mut out = vec![f64::NAN; n];
                for (&i, v) in self.rows.iter().zip(values) {
                    out[i as usize] = v;
                }
                out
            })
            .collect()
    }
}

/// The bytes of one value kept by the evaluation: a root's for an instrument-session, or a
/// measure's for a row.
const VALUE_BYTES: usize = 8;

/// The roots the measures and the rows read ([`measures_read`]), when computing the
/// measures in a pass of their own keeps less than waiting
/// `horizon` sessions with every root (both estimated for `n` instruments and `days`
/// decision days, every instrument a row); `None` to wait.
fn measured_first(search: &Search, n: usize, days: usize) -> Option<Vec<usize>> {
    let horizon = search.horizon();
    if horizon == 0 {
        return None;
    }
    let read = measures_read(search);
    let instrument = |roots: &mut dyn Iterator<Item = usize>| {
        roots.filter(|&k| search.roots[k].instrument).count()
    };
    let waiting = |roots: usize| (horizon + 1) * roots * n * VALUE_BYTES;
    let all = waiting(instrument(&mut (0..search.roots.len())));
    let rows = days * n * (4 + VALUE_BYTES * search.measures.len());
    let first = waiting(instrument(&mut read.iter().copied())) + rows;
    (first < all).then_some(read)
}

/// The most rows of the days `sessions`: per instrument, its sessions within its first and
/// last price rows (every instrument every day without the view's observation index).
fn universe_rows(view: &View, sessions: &[Date]) -> usize {
    let n = view.instrument_ids().count();
    let Some(index) = view.observations() else {
        return n * sessions.len();
    };
    (0..n)
        .map(|i| match index.get(i).span {
            Some((first, last)) => {
                let from = sessions.partition_point(|d| d.0 < first);
                let to = sessions.partition_point(|d| d.0 <= last);
                to.saturating_sub(from)
            }
            None => 0,
        })
        .sum()
}

/// What a search is estimated to hold while it runs (see [`HELD_BYTES`]).
struct Held {
    /// The waiting days (one pass), or the measures and what the first pass holds beyond
    /// the second's history.
    waiting: usize,
    /// The history the evaluation carries from one window to the next (`lane_states`).
    states: usize,
    /// The values of the `median`s and `quantile`s: in the store with the tables' groups,
    /// and in the groups.
    stored: usize,
    values: usize,
}

impl Held {
    fn total(&self) -> usize {
        self.waiting + self.states + self.stored + self.values
    }

    fn describe(&self) -> String {
        format!(
            "measure を待つ日 約{}MB、式の履歴 約{}MB、表をまたいで持つ値 約{}MB、表ごとに持つ値 約{}MB",
            self.waiting / 1_000_000,
            self.states / 1_000_000,
            self.stored / 1_000_000,
            self.values / 1_000_000
        )
    }
}

/// The history the evaluation carries from one window to the next (`lane_states`), for
/// `n` instruments: of every root, and of the roots `read` of the measures' first pass.
/// Counted once per search, for every [`held_bytes`] of it.
struct Histories {
    all: usize,
    read: usize,
}

impl Histories {
    fn new(search: &Search, n: usize, read: Option<&[usize]>) -> Histories {
        let bytes = |roots: &mut dyn Iterator<Item = usize>| {
            let programs: Vec<&Program> = roots.map(|k| &search.roots[k].program).collect();
            let cells: usize = lane_states(&programs).iter().map(|(cells, _)| cells).sum();
            cells * n * STATE_CELL_BYTES
        };
        Histories {
            all: bytes(&mut (0..search.roots.len())),
            read: match read {
                Some(read) if search.horizon() > 0 => bytes(&mut read.iter().copied()),
                _ => 0,
            },
        }
    }
}

/// [`Held`] of `search` run by `pipeline` (its store), with the measures' first pass
/// reading `read` (none: one pass), over at most `rows` rows.
fn held_bytes(
    search: &Search,
    pipeline: &Pipeline<'_>,
    read: Option<&[usize]>,
    histories: &Histories,
    rows: usize,
    sessions: &[Date],
) -> Held {
    let n = pipeline.n;
    let horizon = search.horizon();
    let instrument = |roots: &mut dyn Iterator<Item = usize>| {
        roots.filter(|&k| search.roots[k].instrument).count()
    };
    let states = histories.all;
    let waiting = match read {
        _ if horizon == 0 => 0,
        // The first pass waits with the roots it reads and their history; the second
        // carries every root's history; both keep the measures.
        Some(read) => {
            let first = (horizon + 1) * instrument(&mut read.iter().copied()) * n * VALUE_BYTES
                + histories.read;
            rows * (4 + VALUE_BYTES * search.measures.len()) + first.saturating_sub(states)
        }
        None => (horizon + 1) * instrument(&mut (0..search.roots.len())) * n * VALUE_BYTES,
    };
    let store = &pipeline.store;
    let ids: usize = search
        .tables
        .iter()
        .zip(&pipeline.sinks)
        .filter(|(_, s)| {
            matches!(
                s,
                Sink::Grouped {
                    stored: Some(_),
                    ..
                }
            )
        })
        .map(|(t, _)| Groups::width(group_bound(t, &search.by, sessions, n)))
        .sum();
    // The store's values, and one expression's values again while a table finishes.
    let buffers = store.exprs.len() + usize::from(!store.exprs.is_empty());
    let stored = rows * (VALUE_BYTES * buffers + ids);
    let seeds = search.sample.map_or(0, |s| s.seeds);
    let kept = |agg: &Agg| matches!(agg, Agg::Median(_) | Agg::Quantile(..));
    let per_row: usize = search
        .tables
        .iter()
        .flat_map(|t| &t.aggs)
        .map(|agg| match agg {
            Agg::Median(x) | Agg::Quantile(x, _) if !store.holds(x) => 1,
            Agg::Matched(inner, _) if kept(inner) => seeds,
            Agg::Pool(inner) if kept(inner) => 1,
            _ => 0,
        })
        .sum();
    Held {
        waiting,
        states,
        stored,
        values: rows * VALUE_BYTES * per_row,
    }
}

/// The values a `sector(g)` key can take: the 33 sectors of the TSE classification, the
/// others (`9999`) and unknown. A search whose data has more sector codes fails (its
/// estimate would have been too low); reading the codes first would cost a scan of every
/// classification row (+15% instructions on a sector search).
const SECTOR_KEYS: usize = 35;

/// The most groups of `table` over the days `sessions` of `n` instruments: the product of
/// its keys' values (an unknown key value counts as one), at most [`MAX_GROUPS`]. A
/// `sector(g)` key has [`SECTOR_KEYS`] values.
fn group_bound(table: &Table, by: &[Option<GroupKey>; 2], sessions: &[Date], n: usize) -> usize {
    let distinct = |key: fn(Date) -> i32| {
        let mut values: Vec<i32> = sessions.iter().map(|&d| key(d)).collect();
        values.dedup();
        values.len()
    };
    table
        .keys
        .iter()
        .map(|key| match key {
            GroupKey::Year => distinct(|d| d.ymd().0),
            GroupKey::Month => distinct(|d| {
                let (y, m, _) = d.ymd();
                y * 100 + m as i32
            }),
            GroupKey::Date => sessions.len(),
            GroupKey::Weekday | GroupKey::FillWeekday => 8,
            GroupKey::Segment(n) => sessions.len() / n + 2,
            GroupKey::Part(_) => 2,
            GroupKey::Code => n,
            GroupKey::Regime(_) => 3,
            GroupKey::Bucket(_, k, full) => k + 1 + usize::from(*full),
            GroupKey::Sector(_) => SECTOR_KEYS,
            // Any integer the expression takes: the cap is the bound.
            GroupKey::Key(_) => MAX_GROUPS,
            GroupKey::Stratum(k) => match by[*k] {
                Some(GroupKey::Regime(_)) => 3,
                Some(GroupKey::Bucket(_, k, full)) => k + 1 + usize::from(full),
                _ => SECTOR_KEYS,
            },
        })
        .fold(1usize, |all, values| {
            all.saturating_mul(values).min(MAX_GROUPS)
        })
}

/// The roots the measures and the rows read: the prices, the exits' columns, `where` and
/// the pool.
fn measures_read(search: &Search) -> Vec<usize> {
    let mut read: Vec<usize> = [
        Some(search.open),
        Some(search.close),
        search.raw_close,
        search.high,
        search.low,
        search.filter,
    ]
    .into_iter()
    .flatten()
    .chain(search.entry_where.iter().map(|(k, _)| *k))
    .chain(
        search
            .where_trees
            .iter()
            .flat_map(|&t| search.trees[t].roots()),
    )
    .chain(search.prices.iter().flat_map(|p| {
        [
            p.open,
            p.high,
            p.close,
            p.raw_close,
            p.raw_open,
            p.limit_low,
            p.factor,
        ]
        .into_iter()
        .chain(p.low)
        .chain(p.raw_high)
        .chain(p.raw_low)
    }))
    .chain(search.exits.iter().flat_map(|e| e.columns.iter().copied()))
    .chain(search.sample.and_then(|s| s.pool))
    .chain(search.by.iter().flatten().filter_map(|key| match key {
        GroupKey::Regime(k) | GroupKey::Bucket(k, ..) | GroupKey::Sector(k) | GroupKey::Key(k) => {
            Some(*k)
        }
        _ => None,
    }))
    .collect();
    read.sort_unstable();
    read.dedup();
    read
}

/// `close / open - 1` into `out` for the universe rows where the open is above 0 and the
/// return is finite (the others are left as they are).
fn forward_returns(out: &mut [f64], in_universe: &[bool], open: &[f64], close: &[f64]) {
    let n = out.len();
    let (in_universe, open, close) = (&in_universe[..n], &open[..n], &close[..n]);
    for i in 0..n {
        if !in_universe[i] {
            continue;
        }
        let r = close[i] / open[i] - 1.0;
        if open[i] > 0.0 && r.is_finite() {
            out[i] = r;
        }
    }
}

struct Pipeline<'s> {
    search: &'s Search,
    /// The calendar index of the first decision day, and the benchmarks' levels by
    /// calendar index.
    first: usize,
    levels: Option<&'s Levels>,
    settings: Option<Settings>,
    n: usize,
    days: VecDeque<Day>,
    /// The index (from the first decision day) of `days[0]`.
    base: usize,
    last_row: usize,
    /// One per table of the search.
    sinks: Vec<Sink>,
    /// For `fwd_max_return`: each instrument's last price row (its date), from the view's
    /// observation index; `None` without one.
    last_trades: Option<Vec<i32>>,
    /// The sessions nobody has a row of (K37), whose pending sales the exits do not carry;
    /// `None` without an exit.
    market_days: Option<std::sync::Arc<qrp_data::MarketDays>>,
    /// Per instrument, whether `codes` keeps its rows; `None` without `codes`.
    chosen: Option<Vec<bool>>,
    /// The calendar's observed market days, for the day a decision fills on
    /// (`weekday(fill_date)`); empty without that key.
    calendar: Vec<Date>,
    /// What the delisting measures read; `None` without one.
    delisting: Option<DelistingInfo>,
    /// With `in_budget`: the delisting notices, which ban a purchase from the decision day
    /// they are usable on (as for the Strategy's candidates); empty otherwise.
    gate: DelistingGate,
    /// With `entries`: the counts of each Entry read (`Search::entry_roots` order).
    entry_counts: Vec<EntryCount>,
    /// Per exit with snapshots that a measure reads: the positions bought, and those with each
    /// snapshot unknown on the decision day (`exit_notes`).
    exit_snapshots: Vec<ExitSnapshots>,
    /// With an exit: the delisting notices, which leave the positions they touch without a
    /// value in the answer (`exit_return`); never read by a decision.
    exit_gate: DelistingGate,
    /// Per exit: the positions bought and those left without a value by a notice, summed over
    /// the decision days (`exit_notes`), and the last day's, put by the measures.
    exit_delisting: Vec<ExitCounts>,
    exit_followed: std::sync::Mutex<Vec<Option<ExitCounts>>>,
    /// Whether the measures are computed in a pass of their own.
    mode: Mode,
    /// The values the `median`s and `quantile`s of the tables share.
    store: Store<'s>,
    /// Time spent finalizing days (for `QRP_PROFILE`).
    days_time: std::time::Duration,
    /// Of `days_time`: the measures, and the sinks.
    measures_time: std::time::Duration,
    sinks_time: std::time::Duration,
}

impl<'s> Pipeline<'s> {
    fn new(
        search: &'s Search,
        ids: &[&str],
        settings: Option<Settings>,
        last_row: usize,
        first: usize,
        levels: Option<&'s Levels>,
    ) -> Self {
        let store = Store::default();
        let sinks = search.tables.iter().map(|t| Sink::new(t, &store)).collect();
        Pipeline {
            search,
            first,
            levels,
            settings,
            n: ids.len(),
            days: VecDeque::new(),
            base: 0,
            last_row,
            sinks,
            last_trades: None,
            market_days: None,
            chosen: None,
            calendar: Vec::new(),
            delisting: None,
            gate: DelistingGate::none(),
            entry_counts: vec![EntryCount::default(); search.entry_roots.len()],
            exit_snapshots: ExitSnapshots::of(search),
            exit_gate: DelistingGate::none(),
            exit_delisting: vec![ExitCounts::default(); search.exits.len()],
            exit_followed: std::sync::Mutex::new(vec![None; search.exits.len()]),
            mode: Mode::Single,
            store,
            days_time: std::time::Duration::ZERO,
            measures_time: std::time::Duration::ZERO,
            sinks_time: std::time::Duration::ZERO,
        }
    }

    /// Keeps the values that two or more `median`s and `quantile`s read once for all the
    /// tables ([`Store`]).
    fn share(&mut self) {
        self.store = Store::new(self.search);
        self.sinks = (self.search.tables.iter())
            .map(|t| Sink::new(t, &self.store))
            .collect();
    }

    fn push(&mut self, mut day: Day) -> Result<(), QqlError> {
        // `entry_lit(name)` is not lit on a day the Strategy buys nothing (a delisting notice
        // usable in the decision, supervision), as `grade.entry` counts it; a lit day taken
        // out here is counted once, in the pass whose days are the answer's.
        let counted = !matches!(self.mode, Mode::Measure(_));
        for (e, &(_, k)) in self.search.entry_roots.iter().enumerate() {
            for (i, v) in day.values[k].iter_mut().enumerate() {
                if *v == 1.0
                    && (self.gate.usable(i, day.date.0) || self.gate.supervised(i, day.date.0))
                {
                    *v = 0.0;
                    if counted {
                        self.entry_counts[e].banned += 1;
                    }
                }
            }
        }
        self.days.push_back(day);
        self.advance(false)
    }

    /// Finalizes the waiting days whose measures can be computed (all of them at the end).
    fn advance(&mut self, end: bool) -> Result<(), QqlError> {
        let horizon = match self.mode {
            // The measures are known: a day is aggregated as it comes.
            Mode::Aggregate(_) => 0,
            _ => self.search.horizon(),
        };
        while !self.days.is_empty() && (end || self.days.len() > horizon) {
            if self.base <= self.last_row {
                schedule::checkpoint();
                let started = Instant::now();
                self.finalize()?;
                self.days_time += started.elapsed();
            }
            self.days.pop_front();
            self.base += 1;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), QqlError> {
        self.advance(true)?;
        if self.base <= self.last_row {
            return Err(unavailable(
                "the evaluation ended before the period's last day",
            ));
        }
        if profile::enabled() {
            profile::emit("qql.days", self.days_time, self.base as u64);
            profile::emit("qql.days.measures", self.measures_time, self.base as u64);
            profile::emit("qql.days.sinks", self.sinks_time, self.base as u64);
        }
        Ok(())
    }

    /// The rows of `days[0]` to the sink.
    fn finalize(&mut self) -> Result<(), QqlError> {
        let search = self.search;
        let day = &self.days[0];
        let n = self.n;
        let value = |k: usize, i: usize| -> f64 {
            let v = &day.values[k];
            if v.len() == 1 { v[0] } else { v[i] }
        };
        let counted = !matches!(self.mode, Mode::Measure(_));
        let in_universe: Vec<bool> = (0..n)
            .map(|i| {
                let reason = day.universe[i];
                match (search.universe, &self.settings, search.raw_close) {
                    (UniverseKind::InBudget, Some(settings), Some(raw)) => {
                        let close = value(raw, i);
                        let close = close.is_finite().then_some(close);
                        candidate_reason(reason, day.date, close, settings, qrp_dsl::UNIT)
                            == QualificationReason::Qualified
                            && !self.gate.usable(i, day.date.0)
                            && !self.gate.supervised(i, day.date.0)
                    }
                    _ => reason == QualificationReason::Qualified,
                }
            })
            .collect();
        if counted {
            for (count, &(_, k)) in self.entry_counts.iter_mut().zip(&search.entry_roots) {
                for i in (0..n).filter(|&i| in_universe[i]) {
                    match value(k, i) {
                        1.0 => count.lit += 1,
                        0.0 => count.not_lit += 1,
                        _ => count.unknown += 1,
                    }
                }
            }
        }
        let mut rows: Vec<u32> = (0..n)
            .filter(|&i| {
                in_universe[i]
                    && search.filter.is_none_or(|k| value(k, i) == 1.0)
                    // `entry_lit(name)` is lit (1), `!entry_lit(name)` is not (0); unknown is neither.
                    && search
                        .entry_where
                        .iter()
                        .all(|&(k, negated)| value(k, i) == if negated { 0.0 } else { 1.0 })
                    && search
                        .where_trees
                        .iter()
                        .all(|&t| search.trees[t].value(&|k| value(k, i)) == 1.0)
            })
            .map(|i| i as u32)
            .collect();
        // `codes` and `dates`: only their rows, as `where` keeps them.
        if let Some(chosen) = &self.chosen {
            rows.retain(|&i| chosen[i as usize]);
        }
        if search
            .dates
            .as_ref()
            .is_some_and(|d| d.binary_search(&day.date).is_err())
        {
            rows.clear();
        }
        let pool: Vec<u32> = match search.sample {
            Some(sample) if !rows.is_empty() => (0..n)
                .filter(|&i| in_universe[i] && sample.pool.is_none_or(|k| value(k, i) == 1.0))
                .map(|i| i as u32)
                .collect(),
            _ => Vec::new(),
        };
        // `by`: the universe's strata and the draws within them, apart from the day's
        // plain draws below (empty strata without it).
        let (strata, samples): (Vec<[i64; 2]>, Vec<Vec<u32>>) = if search.by[0].is_some() {
            stratified_day(search, &rows, &pool, &in_universe, &value, day.date)
        } else {
            let samples = match search.sample {
                Some(sample) if sample.draws && !rows.is_empty() => (0..sample.seeds)
                    .map(|s| draw(&pool, rows.len(), sample.seed, s, day.date))
                    .collect(),
                _ => Vec::new(),
            };
            (Vec::new(), samples)
        };
        let pooled = search.sample.is_some_and(|s| s.pooled);
        // The rows a measure that follows each row is computed for.
        let followed: Vec<u32> = if pooled {
            let mut all: Vec<u32> = rows.iter().chain(&pool).copied().collect();
            all.sort_unstable();
            all.dedup();
            all
        } else if samples.is_empty() {
            rows.clone()
        } else {
            let mut all: Vec<u32> = rows
                .iter()
                .chain(samples.iter().flatten())
                .copied()
                .collect();
            all.sort_unstable();
            all.dedup();
            all
        };
        let pool: &[u32] = if pooled { &pool } else { &[] };
        let started = Instant::now();
        let measures = match &mut self.mode {
            Mode::Aggregate(measured) => measured
                .pop_front()
                .ok_or_else(|| unavailable("a decision day without its measures"))?
                .dense(n),
            _ => self.measures(&in_universe, &followed),
        };
        // The measures were computed in this pass (not read back from the pass of their own).
        if !matches!(self.mode, Mode::Aggregate(_)) && !self.exit_snapshots.is_empty() {
            let prices = search.prices.expect("prices of the exits");
            for counted in &mut self.exit_snapshots {
                counted.bought += exit::count_unknown_snapshots(
                    &self.days,
                    &followed,
                    &search.exits[counted.exit],
                    prices,
                    Some(&self.exit_gate),
                    &mut counted.unknown,
                );
            }
        }
        // What the exits left without a value by a delisting notice, once a day.
        let told: Vec<Option<ExitCounts>> = self
            .exit_followed
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .iter_mut()
            .map(Option::take)
            .collect();
        if !matches!(self.mode, Mode::Aggregate(_)) {
            for (sum, day) in self.exit_delisting.iter_mut().zip(told) {
                if let Some(day) = day {
                    sum.bought += day.bought;
                    for (a, b) in sum.left.iter_mut().zip(day.left) {
                        *a += b;
                    }
                }
            }
        }
        self.measures_time += started.elapsed();
        if let Mode::Measure(measured) = &mut self.mode {
            measured.push_back(Measured::sparse(followed, &measures));
            return Ok(());
        }
        let started = Instant::now();
        let column = |c: usize, i: usize| -> f64 {
            match search.columns[c] {
                Column::Let(k) => value(k, i),
                Column::Tree(t) => search.trees[t].value(&|k| value(k, i)),
                Column::Measure(m) => measures[m][i],
                Column::Unread => unreachable!("a let no table reads"),
            }
        };
        let today = Today {
            date: day.date,
            fill: self.calendar.get(self.first + self.base + 1).copied(),
            calendar_index: self.first + self.base,
            session: self.base as u32,
            rows: &rows,
            samples: &samples,
            pool,
            strata: &strata,
        };
        // The day's rows, pool and draws, each with its values computed once for every
        // table whose keys are the day's.
        let pairs = |rows: &[u32]| -> Vec<(u32, u32)> { rows.iter().map(|&i| (0, i)).collect() };
        let (all, pooled, drawn) = (
            pairs(&rows),
            pairs(pool),
            samples.iter().map(|s| pairs(s)).collect::<Vec<_>>(),
        );
        let session = self.base as u32;
        let mut shared = Shared {
            rows: Run::new(&all, &column, session),
            pool: Run::new(&pooled, &column, session),
            samples: drawn
                .iter()
                .map(|d| Run::new(d, &column, session))
                .collect(),
            parts: Vec::new(),
        };
        for (sink, table) in self.sinks.iter_mut().zip(&search.tables) {
            sink.day(search, table, &today, &column, &value, &mut shared)?;
        }
        for (expr, values) in self.store.exprs.iter().zip(&mut self.store.values) {
            let k = shared.rows.values(expr);
            values.extend_from_slice(&shared.rows.values[k].1);
        }
        self.sinks_time += started.elapsed();
        Ok(())
    }
}

/// What the exits' follows left without a value for a reason of the Strategy's rules, summed
/// over the decision days: the positions bought, and the rows left by each reason
/// ([`exit::left_index`]).
#[derive(Clone, Copy, Default)]
struct ExitCounts {
    bought: u64,
    left: [u64; exit::LEFT_REASONS],
}

/// The positions of an exit followed on a decision day: their returns and, as
/// `exit_peak` and `exit_trough`, the highest high and the lowest low over the fill price.
struct ExitRun {
    returns: Vec<f64>,
    span: Vec<(f64, f64)>,
    /// Per instrument, the `exit_state` of one left without a value for a reason of the
    /// Strategy's rules (NaN: none): a delisting notice, supervision, the Exit on the decision
    /// day, a conversion that closed the position out.
    left: Vec<f64>,
}

impl Pipeline<'_> {
    /// The measures of `days[0]` (the waiting days hold their sessions), per instrument;
    /// an exit's only for `followed`.
    fn measures(&self, in_universe: &[bool], followed: &[u32]) -> Vec<Vec<f64>> {
        let search = self.search;
        let n = self.n;
        // Each value is moved out by the last measure that reads it (two names may read one).
        let mut highs = self.highs(in_universe);
        let mut lows = self.lows(in_universe);
        // With `exit_state`, `exit_peak` or `exit_trough`, an exit's positions are followed
        // once for all its measures.
        let wants_state = search.measures.iter().any(|m| {
            matches!(
                m,
                Measure::ExitState(..) | Measure::ExitPeak(..) | Measure::ExitTrough(..)
            )
        });
        let mut exit_runs: Vec<Option<ExitRun>> = if wants_state {
            search.exits.iter().map(|_| None).collect()
        } else {
            Vec::new()
        };
        search
            .measures
            .iter()
            .enumerate()
            .map(|(k, m)| {
                if m.reads_delisting() {
                    return match &self.delisting {
                        Some(info) => info.measure(m, self.first + self.base, in_universe),
                        None => vec![f64::NAN; n],
                    };
                }
                let h = m.horizon();
                let mut out = vec![f64::NAN; n];
                match (m, self.levels) {
                    (Measure::Benchmark(b, _), Some(levels)) => {
                        let r = levels.ret_open(*b, self.first + self.base, h);
                        for (i, out) in out.iter_mut().enumerate() {
                            if in_universe[i] {
                                *out = r;
                            }
                        }
                        return out;
                    }
                    (Measure::Exit(k, _), _) if wants_state => {
                        return self.exit_run(&mut exit_runs, *k, followed).returns.clone();
                    }
                    (Measure::ExitPeak(k, _) | Measure::ExitTrough(k, _), _) => {
                        let run = self.exit_run(&mut exit_runs, *k, followed);
                        let peak = matches!(m, Measure::ExitPeak(..));
                        for &i in followed {
                            let (high, low) = run.span[i as usize];
                            out[i as usize] = if peak { high } else { low };
                        }
                        return out;
                    }
                    (Measure::ExitState(k, _), _) => {
                        let prices = search.prices.expect("prices of the exits");
                        let run = self.exit_run(&mut exit_runs, *k, followed);
                        let returns = &run.returns;
                        let left = &run.left;
                        exit::exit_states(
                            &self.days,
                            followed,
                            &search.exits[*k],
                            prices,
                            returns,
                            left,
                            &mut out,
                        );
                        return out;
                    }
                    (Measure::Exit(k, _), _) => {
                        let prices = search.prices.expect("prices of the exits");
                        // Only the rows read it: a position is followed day by day.
                        let result = exit::exit_returns(
                            &self.days,
                            followed,
                            &search.exits[*k],
                            prices,
                            self.around(),
                            &mut out,
                        );
                        self.told_followed(*k, &result);
                        return out;
                    }
                    _ => {}
                }
                if let Measure::OpenGap = m {
                    if let Some(next) = self.days.get(1) {
                        for (i, out) in out.iter_mut().enumerate() {
                            if !in_universe[i] {
                                continue;
                            }
                            let r = next.values[search.open][i]
                                / self.days[0].values[search.close][i]
                                - 1.0;
                            if next.values[search.open][i] > 0.0 && r.is_finite() {
                                *out = r;
                            }
                        }
                    }
                    return out;
                }
                if let Measure::FwdMin(_) | Measure::FwdMinClose(_) = m {
                    let (_, values) = lows.iter_mut().find(|(x, _)| x == m).expect("lows");
                    return if search.measures[k + 1..].contains(m) {
                        values.clone()
                    } else {
                        std::mem::take(values)
                    };
                }
                if let Measure::FwdMax(..) | Measure::FwdDaysToMax(_) = m {
                    let (_, values) = highs.iter_mut().find(|(x, _)| x == m).expect("highs");
                    return if search.measures[k + 1..].contains(m) {
                        values.clone()
                    } else {
                        std::mem::take(values)
                    };
                }
                if let Measure::FwdOpenReturn(h) = *m {
                    // The open `h + 1` sessions on over the next session's open.
                    if let (Some(next), Some(then)) = (self.days.get(1), self.days.get(h + 1)) {
                        forward_returns(
                            &mut out,
                            in_universe,
                            &next.values[search.open],
                            &then.values[search.open],
                        );
                    }
                    return out;
                }
                if let (Some(next), Some(then)) = (self.days.get(1), self.days.get(h)) {
                    forward_returns(
                        &mut out,
                        in_universe,
                        &next.values[search.open],
                        &then.values[search.close],
                    );
                }
                if let Measure::FwdExcess(_) = m {
                    let (sum, count) = out
                        .iter()
                        .filter(|v| v.is_finite())
                        .fold((0.0, 0usize), |(s, c), v| (s + v, c + 1));
                    let mean = sum / count as f64;
                    for v in &mut out {
                        *v -= mean;
                    }
                }
                out
            })
            .collect()
    }

    /// The returns of exit `k` for `followed`, followed once and kept in `runs`.
    fn around(&self) -> exit::Around<'_> {
        exit::Around {
            market: self.market_days.as_deref(),
            gate: Some(&self.exit_gate),
        }
    }

    /// Puts what a follow of exit `k` told for the day: read by the day's pass, which sums it
    /// once (the measures of one exit may follow it more than once).
    fn told_followed(&self, k: usize, followed: &exit::Followed) {
        let mut told = self.exit_followed.lock().unwrap_or_else(|e| e.into_inner());
        let mut counts = ExitCounts {
            bought: followed.bought,
            ..ExitCounts::default()
        };
        for &(_, why) in &followed.left {
            counts.left[exit::left_index(why)] += 1;
        }
        told[k] = Some(counts);
    }

    fn exit_run<'r>(
        &self,
        runs: &'r mut [Option<ExitRun>],
        k: usize,
        followed: &[u32],
    ) -> &'r ExitRun {
        runs[k].get_or_insert_with(|| {
            let mut returns = vec![f64::NAN; self.n];
            let mut span = vec![(f64::NAN, f64::NAN); self.n];
            let prices = self.search.prices.expect("prices of the exits");
            let result = exit::exit_returns_span(
                &self.days,
                followed,
                &self.search.exits[k],
                prices,
                self.around(),
                &mut returns,
                &mut span,
            );
            let mut left = vec![f64::NAN; self.n];
            for &(i, why) in &result.left {
                left[i as usize] = why;
            }
            self.told_followed(k, &result);
            ExitRun {
                returns,
                span,
                left,
            }
        })
    }

    /// `fwd_min_return(h)` and `fwd_min_vs_close(h)` of `days[0]`: per universe row, the
    /// lowest adjusted low of sessions 1..=h over the adjusted open of session 1 and over the
    /// adjusted close of the decision day, minus 1. The sessions without a low (no trade
    /// that day) are skipped; known under the conditions of [`Pipeline::highs`] (the open
    /// of session 1 — also for the one over the close —, session `h` in the calendar, a
    /// price row up to session `h`). One pass
    /// over the longest horizon serves every horizon.
    fn lows(&self, in_universe: &[bool]) -> Vec<(Measure, Vec<f64>)> {
        let search = self.search;
        let mut horizons: BTreeMap<usize, (bool, bool)> = BTreeMap::new();
        for m in &search.measures {
            match *m {
                Measure::FwdMin(h) => horizons.entry(h).or_default().0 = true,
                Measure::FwdMinClose(h) => horizons.entry(h).or_default().1 = true,
                _ => {}
            }
        }
        let mut out = Vec::new();
        let (Some(low), Some(next)) = (search.low, self.days.get(1)) else {
            for (h, (open, close)) in horizons {
                if open {
                    out.push((Measure::FwdMin(h), vec![f64::NAN; self.n]));
                }
                if close {
                    out.push((Measure::FwdMinClose(h), vec![f64::NAN; self.n]));
                }
            }
            return out;
        };
        let open = &next.values[search.open];
        let decision_close = &self.days[0].values[search.close];
        let mut best = vec![f64::INFINITY; self.n];
        let mut d = 1;
        for (h, (want_open, want_close)) in horizons {
            while d <= h && d < self.days.len() {
                for (best, &v) in best.iter_mut().zip(&self.days[d].values[low]) {
                    // A NaN low (no trade) loses: f64::min returns the other operand.
                    *best = best.min(v);
                }
                d += 1;
            }
            let known = d > h;
            let listed = |i: usize| {
                let (date, close) = (self.days[h].date.0, &self.days[h].values[search.close]);
                match &self.last_trades {
                    Some(last) => last[i] >= date,
                    None => close[i].is_finite(),
                }
            };
            let column = |base: &[f64]| -> Vec<f64> {
                (0..self.n)
                    .map(|i| {
                        let r = best[i] / base[i] - 1.0;
                        // Unknown without the open the position would be bought at.
                        if known
                            && in_universe[i]
                            && open[i] > 0.0
                            && base[i] > 0.0
                            && listed(i)
                            && r.is_finite()
                        {
                            r
                        } else {
                            f64::NAN
                        }
                    })
                    .collect()
            };
            if want_open {
                out.push((Measure::FwdMin(h), column(open)));
            }
            if want_close {
                out.push((Measure::FwdMinClose(h), column(decision_close)));
            }
        }
        out
    }

    /// `fwd_max_return(h, k)` and `fwd_days_to_max(h)` of `days[0]`: per universe row, the
    /// highest adjusted high of sessions k + 1..=h over the adjusted open of session 1, minus
    /// 1, and the session of the highest (the first when it repeats). The sessions without a
    /// high (no trade that day) are skipped; unknown without that open, without session `h`
    /// in the calendar, or when the instrument's last price row is before session `h` (a
    /// delisting within the horizon; a session `h` without a trade keeps the price). A view
    /// without an observation index asks for a close on session `h` instead. One pass over
    /// the longest horizon serves every horizon of the same `k`.
    fn highs(&self, in_universe: &[bool]) -> Vec<(Measure, Vec<f64>)> {
        let search = self.search;
        // By k, the horizons and whether the session of the highest is asked.
        let mut passes: BTreeMap<usize, BTreeMap<usize, bool>> = BTreeMap::new();
        for m in &search.measures {
            match *m {
                Measure::FwdMax(h, k) => {
                    passes.entry(k).or_default().entry(h).or_insert(false);
                }
                Measure::FwdDaysToMax(h) => {
                    passes.entry(0).or_default().insert(h, true);
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        let (Some(high), Some(next)) = (search.high, self.days.get(1)) else {
            for (k, horizons) in passes {
                for (h, days) in horizons {
                    out.push((Measure::FwdMax(h, k), vec![f64::NAN; self.n]));
                    if days {
                        out.push((Measure::FwdDaysToMax(h), vec![f64::NAN; self.n]));
                    }
                }
            }
            return out;
        };
        let open = &next.values[search.open];
        for (k, horizons) in passes {
            let track = horizons.values().any(|days| *days);
            let mut best = vec![f64::NEG_INFINITY; self.n];
            let mut at = vec![0u32; if track { self.n } else { 0 }];
            let mut d = k + 1;
            for (h, days) in horizons {
                while d <= h && d < self.days.len() {
                    let highs = &self.days[d].values[high];
                    if track {
                        for ((best, at), &v) in best.iter_mut().zip(&mut at).zip(highs) {
                            // A NaN high (no trade) is never above.
                            if v > *best {
                                *best = v;
                                *at = d as u32;
                            }
                        }
                    } else {
                        for (best, &v) in best.iter_mut().zip(highs) {
                            // A NaN high (no trade) loses: f64::max returns the other operand.
                            *best = best.max(v);
                        }
                    }
                    d += 1;
                }
                let known: Vec<f64> = if d > h {
                    let (date, close) = (self.days[h].date.0, &self.days[h].values[search.close]);
                    let listed = |i: usize| match &self.last_trades {
                        Some(last) => last[i] >= date,
                        None => close[i].is_finite(),
                    };
                    (0..self.n)
                        .map(|i| {
                            let r = best[i] / open[i] - 1.0;
                            if in_universe[i] && open[i] > 0.0 && listed(i) && r.is_finite() {
                                r
                            } else {
                                f64::NAN
                            }
                        })
                        .collect()
                } else {
                    vec![f64::NAN; self.n]
                };
                if days {
                    let sessions = known
                        .iter()
                        .zip(&at)
                        .map(|(r, &at)| {
                            if r.is_finite() {
                                f64::from(at)
                            } else {
                                f64::NAN
                            }
                        })
                        .collect();
                    out.push((Measure::FwdDaysToMax(h), sessions));
                }
                out.push((Measure::FwdMax(h, k), known));
            }
        }
        out
    }
}

/// The date of each instrument's (by its position in the view's dictionary) last price
/// row, from the view's observation index; `None` for a view written without one.
fn last_trades(view: &View, n: usize) -> Option<Vec<i32>> {
    let index = view.observations()?;
    Some(
        (0..n)
            .map(|i| index.get(i).span.map_or(i32::MIN, |(_, last)| last))
            .collect(),
    )
}

/// The strata of a day with `sample_matched.by` and the draws within them.
#[inline(never)]
fn stratified_day(
    search: &Search,
    rows: &[u32],
    pool: &[u32],
    in_universe: &[bool],
    value: &dyn Fn(usize, usize) -> f64,
    date: Date,
) -> (Vec<[i64; 2]>, Vec<Vec<u32>>) {
    if rows.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let strata = stratum_labels(&search.by, in_universe, value);
    let samples = match search.sample {
        Some(sample) if sample.draws => draw_strata(pool, rows, &strata, sample, date),
        _ => Vec::new(),
    };
    (strata, samples)
}

/// The draws of `sample_matched` with `by`: per seed, as many rows from the pool within
/// each stratum as the day's rows (`rows`) have in it.
#[inline(never)]
fn draw_strata(
    pool: &[u32],
    rows: &[u32],
    strata: &[[i64; 2]],
    sample: Sample,
    date: Date,
) -> Vec<Vec<u32>> {
    let mut plan: BTreeMap<[i64; 2], (usize, Vec<u32>)> = BTreeMap::new();
    for &i in rows {
        plan.entry(strata[i as usize]).or_default().0 += 1;
    }
    for &i in pool {
        if let Some(stratum) = plan.get_mut(&strata[i as usize]) {
            stratum.1.push(i);
        }
    }
    (0..sample.seeds)
        .map(|s| {
            let mut drawn: Vec<u32> = Vec::new();
            for (label, (count, members)) in &plan {
                let mix = (label[0] as u64).wrapping_mul(0x94d0_49bb_1331_11eb)
                    ^ (label[1] as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                drawn.extend(draw(members, *count, sample.seed ^ mix, s, date));
            }
            drawn.sort_unstable();
            drawn
        })
        .collect()
}

/// The values of the keys of `sample_matched.by` for each row of the universe (`NULL_KEY`
/// for an unknown value; 0 for a key not given and for the rows outside the universe).
fn stratum_labels(
    by: &[Option<GroupKey>; 2],
    in_universe: &[bool],
    value: &dyn Fn(usize, usize) -> f64,
) -> Vec<[i64; 2]> {
    let mut labels = vec![[0i64; 2]; in_universe.len()];
    let members: Vec<usize> = (0..in_universe.len()).filter(|&i| in_universe[i]).collect();
    for (slot, key) in by.iter().enumerate() {
        let Some(key) = key else { continue };
        let part: Vec<i64> = match key {
            GroupKey::Regime(k) => members.iter().map(|&i| regime_key(value(*k, i))).collect(),
            GroupKey::Sector(k) => members
                .iter()
                .map(|&i| match value(*k, i) {
                    v if v.is_finite() => v as i64,
                    _ => NULL_KEY,
                })
                .collect(),
            GroupKey::Bucket(k, buckets, _) => {
                let values: Vec<f64> = members.iter().map(|&i| value(*k, i)).collect();
                buckets_of(&values, *buckets, false)
            }
            _ => unreachable!("a stratum key is a regime, bucket or sector"),
        };
        for (&i, label) in members.iter().zip(part) {
            labels[i][slot] = label;
        }
    }
    labels
}

/// `count` rows of `pool` drawn at random without replacement (all of them when the pool
/// is not larger), in pool order, for seed number `s` of `sample_matched` with `seed` on
/// `date`: the draw depends on nothing else (not on the windows of the evaluation).
fn draw(pool: &[u32], count: usize, seed: u64, s: usize, date: Date) -> Vec<u32> {
    if count >= pool.len() {
        return pool.to_vec();
    }
    let mut state = seed
        ^ (s as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ (date.0 as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let mut next = move || {
        // SplitMix64.
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    };
    // A uniform integer below `bound`.
    let mut below = |bound: u64| ((u128::from(next()) * u128::from(bound)) >> 64) as u64;
    let len = pool.len() as u64;
    let mut chosen: Vec<u64> = if count <= 64 {
        // Floyd's algorithm: `count` distinct positions of the pool.
        let mut chosen = Vec::with_capacity(count);
        for j in (len - count as u64)..len {
            let t = below(j + 1);
            chosen.push(if chosen.contains(&t) { j } else { t });
        }
        chosen
    } else {
        // The first `count` of a partial Fisher–Yates shuffle.
        let mut order: Vec<u64> = (0..len).collect();
        for j in 0..count {
            let t = j as u64 + below(len - j as u64);
            order.swap(j, t as usize);
        }
        order.truncate(count);
        order
    };
    chosen.sort_unstable();
    chosen.into_iter().map(|k| pool[k as usize]).collect()
}

/// The bucket 1..=`buckets` of each value by its average rank among the known ones
/// (`NULL_KEY` for an unknown value). With `full`, when fewer than `buckets` values are
/// known (the day's rows with a known value), those all get key 0 (a thin day, apart from
/// the unknown).
fn buckets_of(values: &[f64], buckets: usize, full: bool) -> Vec<i64> {
    let known: Vec<usize> = (0..values.len())
        .filter(|&r| values[r].is_finite())
        .collect();
    let mut out = vec![NULL_KEY; values.len()];
    if full && known.len() < buckets {
        for &r in &known {
            out[r] = 0;
        }
        return out;
    }
    let ranks = average_ranks(&known.iter().map(|&r| values[r]).collect::<Vec<_>>());
    let count = known.len() as f64;
    for (&r, rank) in known.iter().zip(ranks) {
        let b = ((rank - 1.0) / count * buckets as f64).floor() as i64;
        out[r] = b.min(buckets as i64 - 1) + 1;
    }
    out
}

/// Average ranks (1-based, ties share their mean rank) of `values`.
fn average_ranks(values: &[f64]) -> Vec<f64> {
    // The values are known: every index is in the order.
    let order = sorted_known(values);
    debug_assert_eq!(order.len(), values.len());
    let mut ranks = vec![0.0; values.len()];
    let mut i = 0;
    while i < order.len() {
        let mut j = i + 1;
        while j < order.len() && values[order[j] as usize] == values[order[i] as usize] {
            j += 1;
        }
        let rank = (i + j + 1) as f64 / 2.0;
        for &k in &order[i..j] {
            ranks[k as usize] = rank;
        }
        i = j;
    }
    ranks
}

fn pearson(x: &[f64], y: &[f64]) -> f64 {
    let n = x.len() as f64;
    let (mx, my) = (x.iter().sum::<f64>() / n, y.iter().sum::<f64>() / n);
    let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
    for (a, b) in x.iter().zip(y) {
        let (dx, dy) = (a - mx, b - my);
        sxy += dx * dy;
        sxx += dx * dx;
        syy += dy * dy;
    }
    if sxx > 0.0 && syy > 0.0 {
        sxy / (sxx * syy).sqrt()
    } else {
        f64::NAN
    }
}

/// The t of the daily series (by day index) on every `h`-th day, averaged over the `h`
/// offsets from the series' first day (only offsets with more than 2 known days and a
/// positive standard deviation count). A day without rows is a day without a value.
fn t_nonoverlap(series: &[(u32, f64)], h: usize) -> f64 {
    let Some(&(first, _)) = series.first() else {
        return f64::NAN;
    };
    let mut offsets: Vec<Vec<f64>> = vec![Vec::new(); h];
    for &(day, v) in series {
        if v.is_finite() {
            offsets[(day - first) as usize % h].push(v);
        }
    }
    let mut ts = Vec::new();
    for x in &offsets {
        if x.len() <= 2 {
            continue;
        }
        let n = x.len() as f64;
        let mean = x.iter().sum::<f64>() / n;
        let sd = (x.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
        if sd > 0.0 {
            ts.push(mean / sd * n.sqrt());
        }
    }
    if ts.is_empty() {
        f64::NAN
    } else {
        ts.iter().sum::<f64>() / ts.len() as f64
    }
}

/// The `q` quantile of `sorted` with linear interpolation (numpy's default).
pub(crate) fn quantile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let pos = q * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(sorted.len() - 1);
    sorted[lo] + (sorted[hi] - sorted[lo]) * (pos - lo as f64)
}

pub(crate) fn number(v: f64) -> Value {
    if v.is_finite() { json!(v) } else { Value::Null }
}

/// What a grouped search keeps of one aggregation of one group.
enum State {
    /// Welford's running moments and the extremes of the known values.
    Moments {
        n: u64,
        mean: f64,
        m2: f64,
        min: f64,
        max: f64,
    },
    /// The known values (median, quantile).
    Values(Vec<f64>),
    /// A median or quantile of an expression whose values are in the [`Store`]: unknown
    /// until [`Store::finish`] sets it.
    Stored(f64),
    /// The sum and number of the known daily values, and the daily series when the t is
    /// asked (unknown days included, in day order).
    Daily {
        sum: f64,
        days: u64,
        series: Option<Vec<(u32, f64)>>,
    },
    /// Per seed of `sample_matched`: the inner aggregation's state over the drawn rows, and
    /// their rows and days.
    Matched(Vec<(State, u64, u64)>),
    /// `pool`: the inner aggregation's state over the pool, and its rows and days.
    Pool(Box<State>, u64, u64),
}

impl State {
    fn new(agg: &Agg, seeds: usize) -> State {
        match agg {
            Agg::Matched(inner, _) => {
                State::Matched((0..seeds).map(|_| (State::new(inner, 0), 0, 0)).collect())
            }
            Agg::Pool(inner) => State::Pool(Box::new(State::new(inner, 0)), 0, 0),
            Agg::Median(_) | Agg::Quantile(..) => State::Values(Vec::new()),
            Agg::Daily(_) => State::Daily {
                sum: 0.0,
                days: 0,
                series: None,
            },
            Agg::TNonoverlap(..) => State::Daily {
                sum: 0.0,
                days: 0,
                series: Some(Vec::new()),
            },
            _ => State::Moments {
                n: 0,
                mean: 0.0,
                m2: 0.0,
                min: f64::INFINITY,
                max: f64::NEG_INFINITY,
            },
        }
    }
}

/// The values of the expressions whose `median` or `quantile` more than one aggregation
/// of the tables asks for, one per row in the order the rows come (every table has the same
/// rows): each table keeps its rows' groups, not the values (docs/spec/qql.md §4).
#[derive(Default)]
struct Store<'s> {
    exprs: Vec<&'s RowExpr>,
    values: Vec<Vec<f64>>,
    /// While a table finishes: one expression's known values by group (reused).
    scratch: Vec<f64>,
}

impl<'s> Store<'s> {
    fn new(search: &'s Search) -> Store<'s> {
        let mut asked: Vec<(&RowExpr, usize)> = Vec::new();
        for agg in search.tables.iter().flat_map(|t| &t.aggs) {
            if let Agg::Median(x) | Agg::Quantile(x, _) = agg {
                match asked.iter_mut().find(|(e, _)| same(e, x)) {
                    Some((_, n)) => *n += 1,
                    None => asked.push((x, 1)),
                }
            }
        }
        let exprs: Vec<&RowExpr> = asked
            .into_iter()
            .filter(|(_, n)| *n > 1)
            .map(|(e, _)| e)
            .collect();
        let values = vec![Vec::new(); exprs.len()];
        Store {
            exprs,
            values,
            scratch: Vec::new(),
        }
    }

    fn holds(&self, expr: &RowExpr) -> bool {
        self.exprs.iter().any(|e| same(e, expr))
    }

    /// Room for `rows` rows, so that the values do not grow by copying.
    fn reserve(&mut self, rows: usize) {
        for values in &mut self.values {
            values.reserve_exact(rows);
        }
    }

    /// The stored states' `median`s and `quantile`s: per expression and group (`groups[g]` of
    /// the rows whose group in `stored` is `g`), the known values sorted once for all their
    /// reads.
    fn finish(&mut self, table: &Table, groups: &mut [Group], stored: &Groups) {
        match stored {
            Groups::U8(ids) => self.finish_with(table, groups, ids),
            Groups::U16(ids) => self.finish_with(table, groups, ids),
            Groups::U32(ids) => self.finish_with(table, groups, ids),
        }
    }

    fn finish_with<G: GroupId>(&mut self, table: &Table, groups: &mut [Group], ids: &[G]) {
        let reads: Vec<Vec<(usize, f64)>> = self
            .exprs
            .iter()
            .map(|expr| {
                table
                    .aggs
                    .iter()
                    .enumerate()
                    .filter_map(|(k, agg)| match agg {
                        Agg::Median(x) if x == *expr => Some((k, 0.5)),
                        Agg::Quantile(x, q) if x == *expr => Some((k, *q)),
                        _ => None,
                    })
                    .collect()
            })
            .collect();
        if reads.iter().all(Vec::is_empty) {
            return;
        }
        // Each group's slots in one buffer: its rows.
        let mut start = Vec::with_capacity(groups.len() + 1);
        start.push(0);
        for g in groups.iter() {
            start.push(start[start.len() - 1] + g.rows as usize);
        }
        debug_assert_eq!(start[groups.len()], ids.len());
        // Grown only: a group's known values are the slots written in its range.
        if self.scratch.len() < ids.len() {
            self.scratch.resize(ids.len(), 0.0);
        }
        for (values, reads) in self.values.iter().zip(&reads) {
            if reads.is_empty() {
                continue;
            }
            let mut next = start.clone();
            G::scatter(ids, values, &mut next, &mut self.scratch);
            for (g, group) in groups.iter_mut().enumerate() {
                let known = &mut self.scratch[start[g]..next[g]];
                known.sort_unstable_by(f64::total_cmp);
                for &(k, q) in reads {
                    group.states[k] = State::Stored(quantile(known, q));
                }
            }
        }
    }
}

/// One decision day as the sinks read it: its rows (`where`), the rows `sample_matched`
/// drew (per seed) and its whole pool (when an aggregation reads it).
#[derive(Clone, Copy)]
struct Today<'a> {
    date: Date,
    /// The next observed market day, the day a decision fills on (`None` after the last).
    fill: Option<Date>,
    /// The calendar index of the day.
    calendar_index: usize,
    /// The index of the day from the first decision day.
    session: u32,
    rows: &'a [u32],
    samples: &'a [Vec<u32>],
    pool: &'a [u32],
    /// Per instrument, the values of `sample_matched.by` (`NULL_KEY` for an unknown value,
    /// and for the rows outside the universe); empty without `by`.
    strata: &'a [[i64; 2]],
}

/// What the tables of one day share: the values over the day's rows, pool and draws (for
/// the tables whose keys are the day's), and the rows' key parts.
struct Shared<'a> {
    rows: Run<'a>,
    pool: Run<'a>,
    samples: Vec<Run<'a>>,
    parts: Vec<(&'a GroupKey, Vec<i64>)>,
}

struct Group {
    key: [i64; 4],
    rows: u64,
    days: u64,
    states: Vec<State>,
}

/// A detail row: the day, the instrument and the named columns' values.
struct Detail {
    day: Date,
    instrument: u32,
    values: Vec<f64>,
}

enum Sink {
    Detail {
        rows: Vec<Detail>,
        total: u64,
    },
    Grouped {
        index: HashMap<[i64; 4], u32>,
        groups: Vec<Group>,
        total: u64,
        /// Per day: the rows' group and instrument (reused).
        scratch: Vec<(u32, u32)>,
        /// Per aggregation, whether it reads the [`Store`]; and then each row's group, in the
        /// store's order of the rows.
        stores: Vec<bool>,
        stored: Option<Groups>,
    },
}

/// A row's group id in [`Groups`].
trait GroupId: Copy {
    /// Writes each row's value at its group's next slot (`next[g]`), which only a known value
    /// moves on: without a branch per row, an unknown value is written and then overwritten
    /// (a group's slot is short of its range's end while any of its rows is to come).
    fn scatter(ids: &[Self], values: &[f64], next: &mut [usize], scratch: &mut [f64]);
}

impl GroupId for u8 {
    fn scatter(ids: &[u8], values: &[f64], next: &mut [usize], scratch: &mut [f64]) {
        // At most 256 groups (and the end): their slots without bounds checks.
        let mut slots = [0usize; 0x101];
        slots[..next.len()].copy_from_slice(next);
        for (&g, &v) in ids.iter().zip(values) {
            let slot = &mut slots[usize::from(g)];
            scratch[*slot] = v;
            *slot += usize::from(v.is_finite());
        }
        next.copy_from_slice(&slots[..next.len()]);
    }
}

macro_rules! wide_group_id {
    ($t:ty) => {
        impl GroupId for $t {
            fn scatter(ids: &[$t], values: &[f64], next: &mut [usize], scratch: &mut [f64]) {
                for (&g, &v) in ids.iter().zip(values) {
                    let slot = &mut next[g as usize];
                    scratch[*slot] = v;
                    *slot += usize::from(v.is_finite());
                }
            }
        }
    };
}
wide_group_id!(u16);
wide_group_id!(u32);

/// Each row's group, as narrow as the groups so far allow.
enum Groups {
    U8(Vec<u8>),
    U16(Vec<u16>),
    U32(Vec<u32>),
}

impl Default for Groups {
    fn default() -> Self {
        Groups::U8(Vec::new())
    }
}

impl Groups {
    /// The bytes per row for at most `groups` groups.
    fn width(groups: usize) -> usize {
        match groups {
            0..=0x100 => 1,
            0x101..=0x1_0000 => 2,
            _ => 4,
        }
    }

    /// Room for `rows` more ids at the current width.
    fn reserve(&mut self, rows: usize) {
        match self {
            Groups::U8(ids) => ids.reserve_exact(rows),
            Groups::U16(ids) => ids.reserve_exact(rows),
            Groups::U32(ids) => ids.reserve_exact(rows),
        }
    }

    /// Widens the ids to hold the group `g`.
    fn fit(&mut self, g: u32) {
        match self {
            Groups::U8(ids) if g > u32::from(u8::MAX) => {
                let mut wide = Vec::with_capacity(ids.capacity());
                wide.extend(ids.iter().map(|&g| u16::from(g)));
                *self = Groups::U16(wide);
                self.fit(g);
            }
            Groups::U16(ids) if g > u32::from(u16::MAX) => {
                let mut wide = Vec::with_capacity(ids.capacity());
                wide.extend(ids.iter().map(|&g| u32::from(g)));
                *self = Groups::U32(wide);
            }
            _ => {}
        }
    }

    /// Appends the groups `gids[l]` of the rows' local groups `local`.
    fn extend_local(&mut self, gids: &[u32], local: &[u32]) {
        self.fit(gids.iter().copied().max().unwrap_or(0));
        match self {
            // At most 256 local groups: a table without bounds checks.
            Groups::U8(out) if gids.len() <= 0x100 => {
                let mut table = [0u8; 0x100];
                for (t, &g) in table.iter_mut().zip(gids) {
                    *t = g as u8;
                }
                out.extend(local.iter().map(|&l| table[l as u8 as usize]));
            }
            _ => self.extend(0, local.iter().map(|&l| gids[l as usize])),
        }
    }

    /// Appends the group `g` `rows` times.
    fn repeat(&mut self, g: u32, rows: usize) {
        self.fit(g);
        match self {
            Groups::U8(out) => out.resize(out.len() + rows, g as u8),
            Groups::U16(out) => out.resize(out.len() + rows, g as u16),
            Groups::U32(out) => out.resize(out.len() + rows, g),
        }
    }

    /// Appends the groups `ids`, the largest of them `most`.
    fn extend(&mut self, most: u32, ids: impl Iterator<Item = u32>) {
        self.fit(most);
        match self {
            Groups::U8(out) => out.extend(ids.map(|g| g as u8)),
            Groups::U16(out) => out.extend(ids.map(|g| g as u16)),
            Groups::U32(out) => out.extend(ids),
        }
    }

    #[cfg(test)]
    fn iter(&self) -> Box<dyn Iterator<Item = u32> + '_> {
        match self {
            Groups::U8(ids) => Box::new(ids.iter().map(|&g| u32::from(g))),
            Groups::U16(ids) => Box::new(ids.iter().map(|&g| u32::from(g))),
            Groups::U32(ids) => Box::new(ids.iter().copied()),
        }
    }
}

/// One group's rows of one day, with the row expressions' values, the sorted order of
/// their known values and the daily values, each computed once for the aggregations that
/// share them.
struct Run<'a> {
    rows: &'a [(u32, u32)],
    column: &'a dyn Fn(usize, usize) -> f64,
    values: Vec<(&'a RowExpr, Vec<f64>)>,
    orders: Vec<(&'a RowExpr, Vec<u32>)>,
    daily: Vec<(&'a Daily, f64)>,
    /// The day's index (the daily series of `t_nonoverlap` are by day).
    session: u32,
    /// Per expression of `daily_excess`, the day's mean over the pool.
    baselines: Vec<(&'a RowExpr, f64)>,
}

impl<'a> Run<'a> {
    fn new(
        rows: &'a [(u32, u32)],
        column: &'a dyn Fn(usize, usize) -> f64,
        session: u32,
    ) -> Run<'a> {
        Run {
            rows,
            column,
            values: Vec::new(),
            orders: Vec::new(),
            daily: Vec::new(),
            session,
            baselines: Vec::new(),
        }
    }

    /// The mean of the expression's known values (NaN without any).
    fn mean(&mut self, expr: &'a RowExpr) -> f64 {
        let v = self.values(expr);
        let (sum, count) = self.values[v]
            .1
            .iter()
            .filter(|v| v.is_finite())
            .fold((0.0, 0usize), |(s, c), v| (s + v, c + 1));
        if count == 0 {
            f64::NAN
        } else {
            sum / count as f64
        }
    }

    /// The expression's value on each row.
    fn values(&mut self, expr: &'a RowExpr) -> usize {
        if let Some(k) = self.values.iter().position(|(e, _)| same(e, expr)) {
            return k;
        }
        let column = self.column;
        let values = match expr {
            // A column is read as it is (the common case).
            RowExpr::Column(c) => self
                .rows
                .iter()
                .map(|&(_, i)| column(*c, i as usize))
                .collect(),
            _ => self
                .rows
                .iter()
                .map(|&(_, i)| expr.eval(&|c| column(c, i as usize)))
                .collect(),
        };
        self.values.push((expr, values));
        self.values.len() - 1
    }

    /// The rows whose value is known, by ascending value.
    fn order(&mut self, expr: &'a RowExpr) -> usize {
        if let Some(k) = self.orders.iter().position(|(e, _)| same(e, expr)) {
            return k;
        }
        let v = self.values(expr);
        let order = sorted_known(&self.values[v].1);
        self.orders.push((expr, order));
        self.orders.len() - 1
    }

    fn daily(&mut self, daily: &'a Daily) -> f64 {
        if let Some((_, v)) = self.daily.iter().find(|(d, _)| *d == daily) {
            return *v;
        }
        let value = match daily {
            Daily::Mean(x) => self.mean(x),
            Daily::Excess(x) => {
                let baseline = self
                    .baselines
                    .iter()
                    .find(|(e, _)| same(e, x))
                    .map_or(f64::NAN, |(_, b)| *b);
                self.mean(x) - baseline
            }
            Daily::RankCorr(x, y) => {
                let (ox, oy) = (self.order(x), self.order(y));
                let (vx, vy) = (self.values(x), self.values(y));
                let (xs, ys) = (&self.values[vx].1, &self.values[vy].1);
                let both: Vec<bool> = xs
                    .iter()
                    .zip(ys)
                    .map(|(a, b)| a.is_finite() && b.is_finite())
                    .collect();
                let count = both.iter().filter(|b| **b).count();
                if count < 3 {
                    f64::NAN
                } else {
                    let rx = masked_ranks(xs, &self.orders[ox].1, &both);
                    let ry = masked_ranks(ys, &self.orders[oy].1, &both);
                    let (rx, ry): (Vec<f64>, Vec<f64>) = rx
                        .into_iter()
                        .zip(ry)
                        .zip(&both)
                        .filter(|(_, b)| **b)
                        .map(|(pair, _)| pair)
                        .unzip();
                    pearson(&rx, &ry)
                }
            }
        };
        self.daily.push((daily, value));
        value
    }
}

/// The indices of the finite `values` by ascending value (ties in index order): an LSD
/// radix sort of the values' order-preserving bit patterns, 11 bits per pass.
fn sorted_known(values: &[f64]) -> Vec<u32> {
    const BITS: u32 = 11;
    const BUCKETS: usize = 1 << BITS;
    let key = |v: f64| -> u64 {
        let bits = v.to_bits();
        if bits >> 63 == 1 {
            !bits
        } else {
            bits | (1 << 63)
        }
    };
    let mut items: Vec<(u64, u32)> = values
        .iter()
        .enumerate()
        .filter(|(_, v)| v.is_finite())
        .map(|(r, v)| (key(*v), r as u32))
        .collect();
    if items.len() < 256 {
        items.sort_unstable();
        return items.into_iter().map(|(_, r)| r).collect();
    }
    let mut other = vec![(0u64, 0u32); items.len()];
    let mut shift = 0;
    while shift < 64 {
        let mut counts = [0usize; BUCKETS];
        for (k, _) in &items {
            counts[((k >> shift) as usize) & (BUCKETS - 1)] += 1;
        }
        // A pass whose digit is the same for every value changes nothing.
        if counts.contains(&items.len()) {
            shift += BITS;
            continue;
        }
        let mut at = 0;
        for c in counts.iter_mut() {
            let n = *c;
            *c = at;
            at += n;
        }
        for item in &items {
            let b = ((item.0 >> shift) as usize) & (BUCKETS - 1);
            other[counts[b]] = *item;
            counts[b] += 1;
        }
        std::mem::swap(&mut items, &mut other);
        shift += BITS;
    }
    items.into_iter().map(|(_, r)| r).collect()
}

/// Average ranks (1-based) among the rows of `mask`, walking `order` (the known rows by
/// ascending value); other rows get NaN.
fn masked_ranks(values: &[f64], order: &[u32], mask: &[bool]) -> Vec<f64> {
    let mut ranks = vec![f64::NAN; values.len()];
    let kept: Vec<u32> = order
        .iter()
        .copied()
        .filter(|&r| mask[r as usize])
        .collect();
    let mut i = 0;
    while i < kept.len() {
        let mut j = i + 1;
        while j < kept.len() && values[kept[j] as usize] == values[kept[i] as usize] {
            j += 1;
        }
        let rank = (i + j + 1) as f64 / 2.0;
        for &r in &kept[i..j] {
            ranks[r as usize] = rank;
        }
        i = j;
    }
    ranks
}

impl Sink {
    fn new(table: &Table, store: &Store<'_>) -> Sink {
        let stores: Vec<bool> = table
            .aggs
            .iter()
            .map(|a| matches!(a, Agg::Median(x) | Agg::Quantile(x, _) if store.holds(x)))
            .collect();
        if !table.grouped() {
            Sink::Detail {
                rows: Vec::new(),
                total: 0,
            }
        } else {
            Sink::Grouped {
                index: HashMap::new(),
                groups: Vec::new(),
                total: 0,
                scratch: Vec::new(),
                stores: stores.clone(),
                stored: stores.contains(&true).then(Groups::default),
            }
        }
    }

    fn day<'a>(
        &mut self,
        search: &Search,
        table: &'a Table,
        today: &Today<'_>,
        column: &'a dyn Fn(usize, usize) -> f64,
        root: &dyn Fn(usize, usize) -> f64,
        shared: &mut Shared<'a>,
    ) -> Result<(), QqlError> {
        let Today {
            date,
            fill,
            calendar_index,
            session,
            rows,
            samples,
            pool,
            strata,
        } = *today;
        let seeds = search.sample.map_or(0, |s| s.seeds);
        match self {
            Sink::Detail { rows: kept, total } => {
                *total += rows.len() as u64;
                let names = search.names.len();
                let default_order = table.order.is_empty();
                for &i in rows {
                    if default_order && kept.len() >= table.limit + table.offset {
                        break;
                    }
                    kept.push(Detail {
                        day: date,
                        instrument: i,
                        values: (0..names).map(|c| column(c, i as usize)).collect(),
                    });
                }
                if !default_order && kept.len() >= 2 * (table.limit + table.offset).max(64) {
                    let order = &table.order;
                    kept.sort_unstable_by(|a, b| detail_order(order, a, b));
                    kept.truncate(table.limit + table.offset);
                }
                Ok(())
            }
            Sink::Grouped {
                index,
                groups,
                total,
                scratch,
                stores,
                stored,
            } => {
                *total += rows.len() as u64;
                if rows.is_empty() {
                    return Ok(());
                }
                let mut group_of = |key: [i64; 4]| -> Result<u32, QqlError> {
                    if let Some(&g) = index.get(&key) {
                        return Ok(g);
                    }
                    if groups.len() >= MAX_GROUPS {
                        return Err(QqlError::new(
                            "QQL_TOO_MANY_GROUPS",
                            format!(
                                "group_by の組み合わせが{MAX_GROUPS}を超えました。分け方を粗くしてください"
                            ),
                        ));
                    }
                    groups.push(Group {
                        key,
                        rows: 0,
                        days: 0,
                        states: table
                            .aggs
                            .iter()
                            .zip(stores.iter())
                            .map(|(a, &s)| {
                                if s {
                                    State::Stored(f64::NAN)
                                } else {
                                    State::new(a, seeds)
                                }
                            })
                            .collect(),
                    });
                    let g = (groups.len() - 1) as u32;
                    index.insert(key, g);
                    Ok(g)
                };
                let (year, month, _) = date.ymd();
                let day_key = |key: &GroupKey| -> Option<i64> {
                    Some(match key {
                        GroupKey::Year => i64::from(year),
                        GroupKey::Month => i64::from(year) * 100 + i64::from(month),
                        GroupKey::Date => i64::from(date.0),
                        GroupKey::Weekday => weekday(date),
                        GroupKey::Segment(n) => (calendar_index / n) as i64,
                        GroupKey::Part(at) => i64::from(date.0 >= *at),
                        GroupKey::FillWeekday => fill.map_or(NULL_KEY, weekday),
                        GroupKey::Regime(k) if !search.roots[*k].instrument => {
                            regime_key(root(*k, rows[0] as usize))
                        }
                        _ => return None,
                    })
                };
                if let Some(parts) = table.keys.iter().map(day_key).collect::<Option<Vec<i64>>>() {
                    // Every row is in the day's one group.
                    let mut key = [0i64; 4];
                    key[..parts.len()].copy_from_slice(&parts);
                    let gid = group_of(key)?;
                    if let Some(stored) = stored {
                        stored.repeat(gid, rows.len());
                    }
                    let group = &mut groups[gid as usize];
                    group.rows += rows.len() as u64;
                    group.days += 1;
                    for (agg, state) in table.aggs.iter().zip(&mut group.states) {
                        if !agg.sampled() {
                            update(agg, state, &mut shared.rows);
                        }
                    }
                    if !pool.is_empty() {
                        for (agg, state) in table.aggs.iter().zip(&mut group.states) {
                            match (agg, state) {
                                (Agg::Pool(inner), State::Pool(state, rows, days)) => {
                                    *rows += pool.len() as u64;
                                    *days += 1;
                                    update(inner, state, &mut shared.pool);
                                }
                                (
                                    Agg::Daily(Daily::Excess(x))
                                    | Agg::TNonoverlap(Daily::Excess(x), _),
                                    state,
                                ) => {
                                    if !shared.rows.baselines.iter().any(|(e, _)| same(e, x)) {
                                        let baseline = shared.pool.mean(x);
                                        shared.rows.baselines.push((x, baseline));
                                    }
                                    update(agg, state, &mut shared.rows);
                                }
                                _ => {}
                            }
                        }
                    }
                    for (seed, cache) in shared.samples.iter_mut().enumerate() {
                        let drawn = samples[seed].len() as u64;
                        for (agg, state) in table.aggs.iter().zip(&mut group.states) {
                            if let (Agg::Matched(inner, _), State::Matched(states)) = (agg, state) {
                                let (state, rows, days) = &mut states[seed];
                                *rows += drawn;
                                *days += u64::from(drawn > 0);
                                update(inner, state, cache);
                            }
                        }
                    }
                    return Ok(());
                }
                // Per key part: the rows' values (the buckets need the day's ranks), shared by
                // the tables with the same part.
                for key in &table.keys {
                    if shared.parts.iter().any(|(k, _)| *k == key) {
                        continue;
                    }
                    let part = match key {
                        GroupKey::Code => rows.iter().map(|&i| i64::from(i)).collect(),
                        GroupKey::Regime(k) => rows
                            .iter()
                            .map(|&i| regime_key(root(*k, i as usize)))
                            .collect(),
                        GroupKey::Sector(k) => rows
                            .iter()
                            .map(|&i| match root(*k, i as usize) {
                                v if v.is_finite() => v as i64,
                                _ => NULL_KEY,
                            })
                            .collect(),
                        GroupKey::Key(k) => rows
                            .iter()
                            .map(|&i| integer_key(root(*k, i as usize)))
                            .collect(),
                        GroupKey::Bucket(k, buckets, full) => {
                            let values: Vec<f64> =
                                rows.iter().map(|&i| root(*k, i as usize)).collect();
                            buckets_of(&values, *buckets, *full)
                        }
                        GroupKey::Stratum(k) => {
                            rows.iter().map(|&i| today.strata[i as usize][*k]).collect()
                        }
                        day => vec![day_key(day).expect("a key of the day"); rows.len()],
                    };
                    shared.parts.push((key, part));
                }
                let parts: Vec<&[i64]> = table
                    .keys
                    .iter()
                    .map(|key| {
                        shared
                            .parts
                            .iter()
                            .find(|(k, _)| *k == key)
                            .map(|(_, p)| p.as_slice())
                            .expect("computed above")
                    })
                    .collect();
                scratch.clear();
                if table.keys.contains(&GroupKey::Code) {
                    for (r, &i) in rows.iter().enumerate() {
                        let mut key = [0i64; 4];
                        for (p, part) in parts.iter().enumerate() {
                            key[p] = part[r];
                        }
                        scratch.push((group_of(key)?, i));
                    }
                    if let Some(stored) = stored {
                        let most = scratch.iter().map(|&(g, _)| g).max().unwrap_or(0);
                        stored.extend(most, scratch.iter().map(|&(g, _)| g));
                    }
                    scratch.sort_unstable();
                } else {
                    // Few groups a day: each row's group by the day's keys seen so far, then
                    // the rows by group (in instrument order within each).
                    let mut seen: Vec<([i64; 4], u32, u32)> = Vec::new();
                    let mut local: Vec<u32> = Vec::with_capacity(rows.len());
                    for r in 0..rows.len() {
                        let mut key = [0i64; 4];
                        for (p, part) in parts.iter().enumerate() {
                            key[p] = part[r];
                        }
                        let at = match seen.iter().position(|(k, _, _)| *k == key) {
                            Some(at) => at,
                            None => {
                                seen.push((key, group_of(key)?, 0));
                                seen.len() - 1
                            }
                        };
                        seen[at].2 += 1;
                        local.push(at as u32);
                    }
                    let mut next: Vec<usize> = Vec::with_capacity(seen.len());
                    let mut at = 0;
                    for (_, _, n) in &seen {
                        next.push(at);
                        at += *n as usize;
                    }
                    scratch.resize(rows.len(), (0, 0));
                    for (&i, &l) in rows.iter().zip(&local) {
                        let slot = &mut next[l as usize];
                        scratch[*slot] = (seen[l as usize].1, i);
                        *slot += 1;
                    }
                    if let Some(stored) = stored {
                        let gids: Vec<u32> = seen.iter().map(|&(_, g, _)| g).collect();
                        stored.extend_local(&gids, &local);
                    }
                }
                let mut start = 0;
                while start < scratch.len() {
                    let gid = scratch[start].0;
                    let mut end = start + 1;
                    while end < scratch.len() && scratch[end].0 == gid {
                        end += 1;
                    }
                    let run = &scratch[start..end];
                    let group = &mut groups[gid as usize];
                    group.rows += run.len() as u64;
                    group.days += 1;
                    let mut cache = Run::new(run, column, session);
                    if strata.is_empty() {
                        for (agg, state) in table.aggs.iter().zip(&mut group.states) {
                            update(agg, state, &mut cache);
                        }
                    } else {
                        for (agg, state) in table.aggs.iter().zip(&mut group.states) {
                            if !agg.sampled() {
                                update(agg, state, &mut cache);
                            }
                        }
                        update_stratum_draws(
                            table, group, strata, run[0].1, samples, column, session,
                        );
                    }
                    start = end;
                }
                Ok(())
            }
        }
    }

    fn output(
        &mut self,
        search: &Search,
        table: &Table,
        ids: &[&str],
        group_keys: &[String],
        store: &mut Store<'_>,
    ) -> Output {
        let columns = table.output_columns(&search.names);
        let empty = Sessions {
            first: Date(0),
            last: Date(0),
            count: 0,
        };
        match self {
            Sink::Detail { rows, total } => {
                let order = &table.order;
                if !order.is_empty() {
                    rows.sort_unstable_by(|a, b| detail_order(order, a, b));
                }
                let truncated = *total > (table.limit + table.offset) as u64;
                rows.truncate(table.limit + table.offset);
                let out = rows
                    .iter()
                    .skip(table.offset)
                    .map(|r| {
                        let mut row =
                            vec![json!(r.day.to_string()), json!(ids[r.instrument as usize])];
                        row.extend(r.values.iter().map(|v| number(*v)));
                        row
                    })
                    .collect();
                Output {
                    columns,
                    rows: out,
                    total_rows: *total,
                    total_groups: None,
                    tried: None,
                    split: None,
                    truncated,
                    sessions: empty,
                    warmup_sessions: 0,
                    resumed_after: None,
                    delisting_reasons: Vec::new(),
                    entry_counts: Vec::new(),
                    codes_not_stocks: Vec::new(),
                    exit_notes: Vec::new(),
                    tables: Vec::new(),
                    expanded: None,
                    features: Vec::new(),
                }
            }
            Sink::Grouped {
                groups,
                total,
                stored,
                ..
            } => {
                let keys = table.keys.len();
                if let Some(stored) = stored {
                    store.finish(table, groups, stored);
                }
                // Each group's output values, as numbers for ordering.
                let mut listed: Vec<(&Group, Vec<f64>)> = groups
                    .iter_mut()
                    .map(|g| {
                        let values = table
                            .aggs
                            .iter()
                            .zip(&mut g.states)
                            .map(|(agg, state)| finish(agg, state, g.rows, g.days))
                            .collect();
                        (&*g, values)
                    })
                    .collect();
                let (tried, split) = part_summary(table, &listed);
                if let Some(having) = &table.having {
                    listed.retain(|(_, values)| having.eval(&|c| values[c]) == 1.0);
                }
                let order = &table.order;
                listed.sort_by(|a, b| {
                    for o in order {
                        let ordering = if o.column < keys {
                            key_cmp(a.0.key[o.column], b.0.key[o.column], o.descending)
                        } else {
                            value_cmp(a.1[o.column - keys], b.1[o.column - keys], o.descending)
                        };
                        if ordering.is_ne() {
                            return ordering;
                        }
                    }
                    a.0.key.cmp(&b.0.key)
                });
                let total_groups = listed.len();
                let truncated = total_groups > table.limit + table.offset;
                let rows = listed
                    .iter()
                    .skip(table.offset)
                    .take(table.limit)
                    .map(|(g, values)| {
                        let mut row: Vec<Value> = table
                            .keys
                            .iter()
                            .enumerate()
                            .map(|(p, key)| key_json(key, &search.by, g.key[p], ids, group_keys))
                            .collect();
                        for (agg, v) in table.aggs.iter().zip(values) {
                            row.push(match agg {
                                Agg::Count | Agg::Days => json!(*v as u64),
                                _ => number(*v),
                            });
                        }
                        row
                    })
                    .collect();
                Output {
                    columns,
                    rows,
                    total_rows: *total,
                    total_groups: Some(total_groups),
                    tried,
                    split,
                    truncated,
                    sessions: empty,
                    warmup_sessions: 0,
                    resumed_after: None,
                    delisting_reasons: Vec::new(),
                    entry_counts: Vec::new(),
                    codes_not_stocks: Vec::new(),
                    exit_notes: Vec::new(),
                    tables: Vec::new(),
                    expanded: None,
                    features: Vec::new(),
                }
            }
        }
    }
}

/// With a `part(...)` key: the combinations of the other keys that were tried, and how the
/// order of the first aggregation across them in the learning part holds in the evaluation
/// part (Spearman of the two, and the evaluation place of the best of the learning part;
/// 1 is the best, equals share the better place). Both are `None` without a `part` key.
fn part_summary(table: &Table, listed: &[(&Group, Vec<f64>)]) -> (Option<usize>, Option<Value>) {
    let Some(p) = table
        .keys
        .iter()
        .position(|k| matches!(k, GroupKey::Part(_)))
    else {
        return (None, None);
    };
    let mut seen: HashMap<[i64; 4], usize> = HashMap::new();
    let mut learn = Vec::new();
    let mut test = Vec::new();
    for (g, values) in listed {
        let mut rest = g.key;
        rest[p] = 0;
        let at = *seen.entry(rest).or_insert_with(|| {
            learn.push(f64::NAN);
            test.push(f64::NAN);
            learn.len() - 1
        });
        let target = if g.key[p] == 0 { &mut learn } else { &mut test };
        target[at] = values.first().copied().unwrap_or(f64::NAN);
    }
    let tried = seen.len();
    let both: Vec<(f64, f64)> = learn
        .iter()
        .zip(&test)
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .map(|(a, b)| (*a, *b))
        .collect();
    let (l, t): (Vec<f64>, Vec<f64>) = both.iter().copied().unzip();
    let best = (0..l.len()).fold(None, |best: Option<usize>, i| match best {
        Some(b) if l[b] >= l[i] => Some(b),
        _ => Some(i),
    });
    let place = best.map(|b| 1 + t.iter().filter(|v| **v > t[b]).count());
    let split = json!({
        "combinations_in_both_parts": both.len(),
        "rank_corr": number(crate::portfolio::spearman(&l, &t)),
        "best_in_learn": best.map(|b| json!({
            "learn": number(l[b]),
            "test": number(t[b]),
            "test_place": place,
            "of": both.len(),
        })),
    });
    (Some(tried), Some(split))
}

/// The draws of the stratum of the row `first` (of the keys the table has) to the group's
/// `matched` aggregations, seed by seed.
#[inline(never)]
fn update_stratum_draws<'a>(
    table: &'a Table,
    group: &mut Group,
    strata: &[[i64; 2]],
    first: u32,
    samples: &[Vec<u32>],
    column: &'a dyn Fn(usize, usize) -> f64,
    session: u32,
) {
    let label = strata[first as usize];
    let used = |k: usize| table.keys.contains(&GroupKey::Stratum(k));
    for (seed, drawn) in samples.iter().enumerate() {
        let pairs: Vec<(u32, u32)> = drawn
            .iter()
            .filter(|&&i| (0..2).all(|k| !used(k) || strata[i as usize][k] == label[k]))
            .map(|&i| (0, i))
            .collect();
        let mut drawn_cache = Run::new(&pairs, column, session);
        for (agg, state) in table.aggs.iter().zip(&mut group.states) {
            if let (Agg::Matched(inner, _), State::Matched(states)) = (agg, state) {
                let (state, rows, days) = &mut states[seed];
                *rows += pairs.len() as u64;
                *days += u64::from(!pairs.is_empty());
                update(inner, state, &mut drawn_cache);
            }
        }
    }
}

/// Adds one group's rows of one day (`cache`) to the aggregation's state.
fn update<'a>(agg: &'a Agg, state: &mut State, cache: &mut Run<'a>) {
    match (agg, state) {
        (Agg::Count | Agg::Days, _) => {}
        (
            Agg::Mean(x) | Agg::Std(x) | Agg::Sum(x) | Agg::SumSq(x) | Agg::Min(x) | Agg::Max(x),
            State::Moments {
                n,
                mean,
                m2,
                min,
                max,
            },
        ) => {
            let k = cache.values(x);
            for &v in &cache.values[k].1 {
                if !v.is_finite() {
                    continue;
                }
                *n += 1;
                let delta = v - *mean;
                *mean += delta / *n as f64;
                *m2 += delta * (v - *mean);
                *min = min.min(v);
                *max = max.max(v);
            }
        }
        (Agg::Median(_) | Agg::Quantile(..), State::Stored(_)) => {}
        (Agg::Median(x) | Agg::Quantile(x, _), State::Values(values)) => {
            let k = cache.values(x);
            values.extend(cache.values[k].1.iter().filter(|v| v.is_finite()));
        }
        // The known values and, in `mean`, how many are above 0.
        (Agg::Known(x), State::Moments { n, .. }) => {
            let k = cache.values(x);
            *n += cache.values[k].1.iter().filter(|v| v.is_finite()).count() as u64;
        }
        (Agg::Win(x), State::Moments { n, mean, .. }) => {
            let k = cache.values(x);
            for &v in &cache.values[k].1 {
                if v.is_finite() {
                    *n += 1;
                    *mean += f64::from(u8::from(v > 0.0));
                }
            }
        }
        (Agg::Daily(daily) | Agg::TNonoverlap(daily, _), State::Daily { sum, days, series }) => {
            let v = cache.daily(daily);
            if v.is_finite() {
                *sum += v;
                *days += 1;
            }
            if let Some(series) = series {
                series.push((cache.session, v));
            }
        }
        _ => unreachable!("each aggregation has its own state"),
    }
}

fn finish(agg: &Agg, state: &mut State, rows: u64, days: u64) -> f64 {
    match (agg, state) {
        (Agg::Matched(inner, spread), State::Matched(states)) => {
            let mut values: Vec<f64> = states
                .iter_mut()
                .map(|(state, rows, days)| finish(inner, state, *rows, *days))
                .filter(|v| v.is_finite())
                .collect();
            let n = values.len() as f64;
            match spread {
                Spread::Mean if !values.is_empty() => values.iter().sum::<f64>() / n,
                Spread::Sd if values.len() > 1 => {
                    let mean = values.iter().sum::<f64>() / n;
                    (values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt()
                }
                Spread::Quantile(q) => {
                    values.sort_unstable_by(f64::total_cmp);
                    quantile(&values, *q)
                }
                _ => f64::NAN,
            }
        }
        (Agg::Pool(inner), State::Pool(state, rows, days)) => finish(inner, state, *rows, *days),
        (Agg::Count, _) => rows as f64,
        (Agg::Days, _) => days as f64,
        (Agg::Known(_), State::Moments { n, .. }) => *n as f64,
        (Agg::Mean(_), State::Moments { n, mean, .. }) if *n > 0 => *mean,
        (Agg::Win(_), State::Moments { n, mean, .. }) if *n > 0 => *mean / *n as f64,
        (Agg::Std(_), State::Moments { n, m2, .. }) if *n > 1 => (*m2 / (*n - 1) as f64).sqrt(),
        // The sum is `n·mean`, the sum of squares `m2 + n·mean²` (both of Welford's moments).
        (Agg::Sum(_), State::Moments { n, mean, .. }) if *n > 0 => *n as f64 * *mean,
        (Agg::SumSq(_), State::Moments { n, mean, m2, .. }) if *n > 0 => {
            *m2 + *n as f64 * *mean * *mean
        }
        (Agg::Min(_), State::Moments { n, min, .. }) if *n > 0 => *min,
        (Agg::Max(_), State::Moments { n, max, .. }) if *n > 0 => *max,
        (Agg::Median(_), State::Values(values)) => {
            values.sort_unstable_by(f64::total_cmp);
            quantile(values, 0.5)
        }
        (Agg::Quantile(_, q), State::Values(values)) => {
            values.sort_unstable_by(f64::total_cmp);
            quantile(values, *q)
        }
        (Agg::Median(_) | Agg::Quantile(..), State::Stored(value)) => *value,
        (Agg::Daily(_), State::Daily { sum, days, .. }) if *days > 0 => *sum / *days as f64,
        (
            Agg::TNonoverlap(_, h),
            State::Daily {
                series: Some(series),
                ..
            },
        ) => t_nonoverlap(series, *h),
        _ => f64::NAN,
    }
}

/// A `regime` key's part of a condition's value.
fn regime_key(value: f64) -> i64 {
    match value {
        1.0 => 1,
        0.0 => 0,
        _ => NULL_KEY,
    }
}

fn key_json(
    key: &GroupKey,
    by: &[Option<GroupKey>; 2],
    value: i64,
    ids: &[&str],
    group_keys: &[String],
) -> Value {
    if value == NULL_KEY {
        return Value::Null;
    }
    match key {
        GroupKey::Stratum(k) => match by[*k] {
            Some(inner) => key_json(&inner, by, value, ids, group_keys),
            None => json!(value),
        },
        GroupKey::Year | GroupKey::Bucket(..) | GroupKey::Key(_) | GroupKey::Segment(_) => {
            json!(value)
        }
        GroupKey::Month => json!(format!("{:04}-{:02}", value / 100, value % 100)),
        GroupKey::Date => json!(Date(value as i32).to_string()),
        GroupKey::Weekday | GroupKey::FillWeekday => json!(value),
        GroupKey::Part(_) => json!(if value == 0 { "learn" } else { "test" }),
        GroupKey::Code => json!(ids[value as usize]),
        GroupKey::Regime(_) => json!(value == 1),
        GroupKey::Sector(_) => json!(group_keys[value as usize]),
    }
}

/// The group of a `key(x)` value: the integer itself; an unknown, non-finite, fractional or
/// too large value is the null group.
fn integer_key(v: f64) -> i64 {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 9_007_199_254_740_992.0 {
        v as i64
    } else {
        NULL_KEY
    }
}

/// The weekday of a day, Monday 1 … Sunday 7 (1970-01-01 was a Thursday).
fn weekday(day: Date) -> i64 {
    i64::from((day.0 + 3).rem_euclid(7) + 1)
}

fn key_cmp(a: i64, b: i64, descending: bool) -> std::cmp::Ordering {
    match (a == NULL_KEY, b == NULL_KEY) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        _ if descending => b.cmp(&a),
        _ => a.cmp(&b),
    }
}

/// Unknown values last whichever the direction.
fn value_cmp(a: f64, b: f64, descending: bool) -> std::cmp::Ordering {
    match (a.is_finite(), b.is_finite()) {
        (false, false) => std::cmp::Ordering::Equal,
        (false, true) => std::cmp::Ordering::Greater,
        (true, false) => std::cmp::Ordering::Less,
        _ if descending => b.total_cmp(&a),
        _ => a.total_cmp(&b),
    }
}

fn detail_order(order: &[crate::query::Order], a: &Detail, b: &Detail) -> std::cmp::Ordering {
    for o in order {
        let ordering = match o.column {
            0 if o.descending => b.day.cmp(&a.day),
            0 => a.day.cmp(&b.day),
            1 if o.descending => b.instrument.cmp(&a.instrument),
            1 => a.instrument.cmp(&b.instrument),
            c => value_cmp(a.values[c - 2], b.values[c - 2], o.descending),
        };
        if ordering.is_ne() {
            return ordering;
        }
    }
    (a.day, a.instrument).cmp(&(b.day, b.instrument))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The values a search holds: the store's (one per row and expression, and each
    /// reading table's groups), the groups' own, and the waiting days.
    #[test]
    fn a_window_buffer_holds_each_day_s_row_in_whatever_order_the_lanes_come() {
        let mut buffer = WindowBuffer {
            first_day: usize::MAX,
            lanes_seen: 0,
            rows: Vec::new(),
        };
        // Five lanes of two days: lanes 3 and 4 first, then 0 and 1, then 2.
        buffer.put(5, 3, 7, &[30.0, 31.0, 40.0, 41.0], 2);
        assert!(buffer.rows[0][..3].iter().all(|v| v.is_nan()));
        buffer.put(5, 0, 7, &[0.0, 1.0, 10.0, 11.0], 2);
        buffer.put(5, 2, 7, &[20.0, 21.0], 1);
        assert_eq!(buffer.lanes_seen, 5);
        assert_eq!(
            buffer.rows,
            vec![
                vec![0.0, 10.0, 20.0, 30.0, 40.0],
                vec![1.0, 11.0, 21.0, 31.0, 41.0]
            ]
        );
        // The next window starts over.
        buffer.put(5, 0, 9, &[5.0], 1);
        assert_eq!((buffer.lanes_seen, &buffer.rows), (1, &vec![vec![5.0]]));
    }

    #[test]
    fn the_held_values_are_estimated_by_where_they_are_kept() {
        let search = crate::compile(
            &json!({
                "kind": "search",
                "period": {"from": "2024-01-15", "to": "2024-04-30"},
                "let": {"prox": "s.adj_close / rolling_max(s.adj_close, 5)"},
                "measure": {"r": "fwd_return(3)"},
                "group_by": ["year(date)"],
                "agg": {"q": "quantile(r, 0.9)", "m": "median(prox)"},
                "tables": [
                    {"name": "a", "group_by": ["bucket(prox, 2)"], "agg": {"med": "median(r)"}},
                    {"name": "b", "group_by": ["month(date)"], "agg": {"n": "count()"}},
                ],
            }),
            &qrp_dsl::expand::NoFeatures,
        )
        .unwrap();
        let ids = ["a", "b", "c"];
        let mut pipeline = Pipeline::new(&search, &ids, None, 0, 0, None);
        let sessions: Vec<Date> = (0..3).map(|d| Date(19_737 + d)).collect();
        // Unshared: every median and quantile in its groups.
        let histories = Histories::new(&search, 3, None);
        let own = held_bytes(&search, &pipeline, None, &histories, 1000, &sessions);
        assert_eq!((own.stored, own.values), (0, 1000 * 8 * 3));
        pipeline.share();
        assert_eq!(pipeline.store.exprs.len(), 1);
        let held = held_bytes(&search, &pipeline, None, &histories, 1000, &sessions);
        // r in the store, and again while a table finishes; two tables, each with one byte for
        // its group (at most 3 and 1×3 groups); prox's median in its group.
        assert_eq!(held.stored, 1000 * (8 + 8 + 2));
        assert_eq!(held.values, 1000 * 8);
        let roots = search.roots.iter().filter(|r| r.instrument).count();
        assert_eq!(held.waiting, 4 * roots * 3 * 8);
        // The history between windows: rolling_max(…, 5)'s earlier days per instrument.
        let states = |roots: &mut dyn Iterator<Item = usize>| {
            let programs: Vec<&Program> = roots.map(|k| &search.roots[k].program).collect();
            let cells: usize = lane_states(&programs).iter().map(|(c, _)| c).sum();
            cells * 3 * STATE_CELL_BYTES
        };
        let all = states(&mut (0..search.roots.len()));
        assert_eq!(all, 4 * 3 * STATE_CELL_BYTES);
        assert_eq!(held.states, all);
        // Two passes: the measures, and what the first pass holds beyond the second's history.
        let read = measures_read(&search);
        let histories = Histories::new(&search, 3, Some(&read));
        let first = held_bytes(&search, &pipeline, Some(&read), &histories, 1000, &sessions);
        let first_pass = 4 * read.len() * 3 * 8 + states(&mut read.iter().copied());
        assert_eq!(
            first.waiting,
            1000 * (4 + 8) + first_pass.saturating_sub(all)
        );
    }

    /// The ids widen as the groups grow, and keep the earlier rows' groups.
    #[test]
    fn group_ids_widen_with_the_groups() {
        let mut ids = Groups::default();
        ids.extend(3, [1, 3].into_iter());
        assert!(matches!(ids, Groups::U8(_)));
        ids.extend(300, [300].into_iter());
        assert!(matches!(ids, Groups::U16(_)));
        ids.extend(70_000, [70_000, 2].into_iter());
        assert!(matches!(ids, Groups::U32(_)));
        assert_eq!(ids.iter().collect::<Vec<_>>(), vec![1, 3, 300, 70_000, 2]);
        assert_eq!(Groups::width(256), 1);
        assert_eq!(Groups::width(257), 2);
        assert_eq!(Groups::width(65_537), 4);
    }

    #[test]
    fn ranks_average_ties() {
        assert_eq!(
            average_ranks(&[3.0, 1.0, 3.0, 2.0]),
            vec![3.5, 1.0, 3.5, 2.0]
        );
    }

    #[test]
    fn radix_order_is_the_comparison_order() {
        let mut values: Vec<f64> = (0..5000)
            .map(|i| ((i * 7919) % 1013) as f64 * if i % 3 == 0 { -0.37 } else { 1.21 })
            .collect();
        values.extend([f64::NAN, -0.0, 0.0, 1e300, -1e-300, f64::INFINITY]);
        let mut expected: Vec<u32> = (0..values.len() as u32)
            .filter(|&r| values[r as usize].is_finite())
            .collect();
        expected.sort_by(|&a, &b| {
            values[a as usize]
                .total_cmp(&values[b as usize])
                .then(a.cmp(&b))
        });
        assert_eq!(sorted_known(&values), expected);
        assert_eq!(sorted_known(&values[..10]), {
            let mut e: Vec<u32> = (0..10).collect();
            e.sort_by(|&a, &b| {
                values[a as usize]
                    .total_cmp(&values[b as usize])
                    .then(a.cmp(&b))
            });
            e
        });
    }

    #[test]
    fn quantiles_interpolate() {
        assert_eq!(quantile(&[1.0, 2.0, 3.0, 4.0], 0.5), 2.5);
        assert_eq!(quantile(&[1.0], 0.9), 1.0);
    }

    #[test]
    fn nonoverlapping_t_averages_the_offsets() {
        let series: Vec<(u32, f64)> = (0..40).map(|i| (i, (i % 7) as f64 + 1.0)).collect();
        let t = t_nonoverlap(&series, 20);
        // Offsets have 2 days each: none counts.
        assert!(t.is_nan());
        let t = t_nonoverlap(&series, 5);
        assert!(t.is_finite() && t > 0.0);
    }
}
