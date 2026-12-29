//! QQL (docs/spec/qql.md): the one way to query the Data Plane for the screen, the AI (MCP)
//! and the CLI. This crate holds the lower layer, `search`: a table of decision day ×
//! instrument whose columns are DSL expressions evaluated with the Preview evaluator,
//! filtered by a DSL condition, with measure columns (values after the decision day) that
//! only the aggregations may read, grouped and aggregated on the server, and capped in the
//! rows it returns. Every run is appended to the query history.

// No unsafe code in the computation (docs/spec/verification.md §1.1).
#![forbid(unsafe_code)]

pub mod account;
pub mod benchmark;
pub mod chart_svg;
pub mod charts;
pub mod cross_check;
mod exit;
mod exit_notes;
mod expr;
pub mod fx;
pub mod fx_book;
mod fx_forming;
pub mod fx_rate;
pub mod fx_search;
pub mod fx_segments;
pub mod fx_shapes;
pub mod fx_sweep;
pub mod fx_trial;
pub mod fx_trial_auto;
pub mod fx_trial_chance;
pub mod fx_trial_effects;
pub mod fx_trial_narrow;
pub mod fx_trial_pairs;
pub mod fx_trial_roll;
pub mod fx_trial_vary;
mod grade;
mod history;
pub mod instruments;
pub mod multiple_testing;
pub mod portfolio;
mod query;
mod results;
mod run;
pub mod series;
mod template;
mod trade_stats;
pub mod tried;

pub use expr::{Agg, Daily, GroupKey, MAX_HORIZON, MEASURE_FUNCTIONS, Measure, RowExpr};
pub use history::{Entry, History};
pub use query::{
    Column, DEFAULT_INPUTS, DEFAULT_LIMIT, MAX_KEYS, MAX_LIMIT, Order, Root, Search,
    StrategyResolver, UniverseKind, compile, compile_with,
};
pub use results::{is_query_id, run_id};
pub use run::{
    MAX_GROUPS, Output, Passes, Sessions, Share, evaluation_passes_on_this_thread, explain_search,
    run, run_with,
};

/// SHA-256 (hex) of a JSON value's text, the digest of a query or a result.
pub fn digest(value: &serde_json::Value) -> String {
    use sha2::Digest;
    query::hex(&sha2::Sha256::digest(value.to_string().as_bytes()))
}

/// A query that cannot run: a refusal before anything is read, or the evaluation's
/// failure. `code` is a `QQL_*` code, a DSL diagnostic or evaluation code, or
/// `SETTINGS_REQUIRED` / `INVALID_RANGE`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct QqlError {
    pub code: &'static str,
    pub message: String,
    /// `DSL_INSUFFICIENT_HISTORY` only: the first day (`YYYY-MM-DD`) a period can start on, or
    /// `Some(None)` when no start works (the warm-up needs history before the calendar's
    /// first day). `None` for every other error.
    pub earliest_from: Option<Option<String>>,
}

impl QqlError {
    /// An unknown field's message drops the list of every field when it names near ones
    /// (`qrp_dsl::brief_of_fields`): a QQL error is its text alone, and the list is long.
    pub fn new(code: &'static str, message: impl Into<String>) -> QqlError {
        let message = message.into();
        QqlError {
            code,
            message: match qrp_dsl::brief_of_fields(&message) {
                std::borrow::Cow::Owned(brief) => brief,
                std::borrow::Cow::Borrowed(_) => message,
            },
            earliest_from: None,
        }
    }

    /// An evaluation's failure, with what it says structurally.
    pub fn from_eval(error: qrp_dsl::EvalError) -> QqlError {
        QqlError {
            code: error.code,
            message: error.message,
            earliest_from: error.earliest_from.map(|day| day.map(|d| d.to_string())),
        }
    }

    /// The first day a period can start on, for `DSL_INSUFFICIENT_HISTORY`.
    pub fn with_earliest_from(mut self, day: Option<qrp_data::Date>) -> QqlError {
        self.earliest_from = Some(day.map(|d| d.to_string()));
        self
    }
}

impl std::fmt::Display for QqlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for QqlError {}
