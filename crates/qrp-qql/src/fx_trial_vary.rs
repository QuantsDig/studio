//! `fx_trial_vary` (docs/spec/qql.md §2.11c): one `fx_trial` tried with each choice of the values of
//! the names its rules read (`vary`), every choice of the values one run, and a row of each run's summary.
//!
//! The runs are made by the caller, one after another over the same bars; this module names
//! the trial of each run ([`compile`]) and keeps a row of each as it comes ([`Rows`]).

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::QqlError;
use crate::fx_trial::FxTrial;
use crate::fx_trial_chance::Chance;
use crate::fx_trial_effects::Effects;
use crate::fx_trial_narrow::Narrow;
use crate::fx_trial_roll::{MAX_ROLL_CELLS, Roll, Summed};
use qrp_data::schedule;

/// The most names varied in one query.
pub const MAX_AXES: usize = 6;
/// The most runs of one query (the product of the axes' values).
pub const MAX_RUNS: usize = 10_000;
/// The most of runs × bars of the period (in the frame followed) of one query: 10,000 runs
/// over a year of minutes rounded up to 400,000 bars. The time goes with the product (the
/// production machine ran 2,000 runs over 375,482 bars in 14.3–15.4 seconds, 2026-12-04);
/// the memory does not (a synthetic year of minutes, 2026-12-06: 244MB at 2,000 runs, 353MB
/// at 10,000; docs/spec/qql.md §2.11c).
pub const MAX_RUN_BARS: usize = 4_000_000_000;

/// The keys of an `fx_trial` not taken: those that shape its list of trades or add tables to
/// it (a run gives one row), and a saved Strategy (its rules are the script's, and read no name of `vary`).
const NOT_TAKEN: [&str; 6] = [
    "limit",
    "order",
    "horizons",
    "trade_stats",
    "expected",
    "strategy",
];

/// What a run's row says after its values, each read from the trial's `summary.all`.
const SAID: [&str; 12] = [
    "trades",
    "wins",
    "losses",
    "win_rate",
    "sum_return",
    "mean_return",
    "sum_pips",
    "mean_pips",
    "gross_profit",
    "gross_loss",
    "profit_factor",
    "mean_bars",
];

/// What a row says with `assets` (the runs of several pairs together): what the pairs' own
/// counts and sums give exactly, as returns (a pip is not one size across the pairs), then
/// how many of the pairs came to a gain and how many traded at all.
const SAID_TOGETHER: [&str; 12] = [
    "trades",
    "wins",
    "losses",
    "win_rate",
    "sum_return",
    "mean_return",
    "gross_profit",
    "gross_loss",
    "profit_factor",
    "mean_bars",
    "positive_pairs",
    "pairs_traded",
];

/// [`SAID`] with `daily`: `day_ratio` after it.
const SAID_DAILY: [&str; 13] = [
    "trades",
    "wins",
    "losses",
    "win_rate",
    "sum_return",
    "mean_return",
    "sum_pips",
    "mean_pips",
    "gross_profit",
    "gross_loss",
    "profit_factor",
    "mean_bars",
    "day_ratio",
];

/// [`SAID_TOGETHER`] with `daily`.
const SAID_TOGETHER_DAILY: [&str; 13] = [
    "trades",
    "wins",
    "losses",
    "win_rate",
    "sum_return",
    "mean_return",
    "gross_profit",
    "gross_loss",
    "profit_factor",
    "mean_bars",
    "positive_pairs",
    "pairs_traded",
    "day_ratio",
];

/// What a row says: of one `asset` or of `assets` together, with `daily` or without.
fn said_of(together: bool, daily: bool) -> &'static [&'static str] {
    match (together, daily) {
        (false, false) => &SAID,
        (false, true) => &SAID_DAILY,
        (true, false) => &SAID_TOGETHER,
        (true, true) => &SAID_TOGETHER_DAILY,
    }
}

/// What `narrow` and `effects` read when `by` is left out: `day_ratio` where a row says it
/// (with `daily`), `mean_return` where it does not.
pub(crate) fn default_by(said: &[&str]) -> &'static str {
    if said.contains(&"day_ratio") {
        "day_ratio"
    } else {
        "mean_return"
    }
}

/// `day_ratio`: the mean of the days' summed returns over their standard deviation, over
/// `days` trading days of which only those with a trade closed are in `sums` (the others
/// are 0). `None` with fewer than two days, or when no day differs from another.
fn day_ratio(days: usize, sums: impl Iterator<Item = f64>) -> Option<f64> {
    if days < 2 {
        return None;
    }
    let (sum, squares) = sums.fold((0.0, 0.0), |(sum, squares), day| {
        (sum + day, squares + day * day)
    });
    let mean = sum / days as f64;
    let variance = (squares - days as f64 * mean * mean) / (days as f64 - 1.0);
    (variance > 0.0).then(|| mean / variance.sqrt())
}

/// The most stages of `refine` after the grid.
pub const MAX_STAGES: usize = 3;
/// The most points a stage of `refine` goes around.
pub const MAX_AROUND: usize = 5;

/// The most rows of `run_days` (a run's trading day with a trade closed or entered on it)
/// of one answer.
pub const MAX_DAY_ROWS: usize = 200_000;

/// `refine`: after the grid, the runs around the points whose neighbourhood did best.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Refine {
    /// The figure a point is chosen by (the larger the better): its place in
    /// [`FxTrialVary::said`].
    by: usize,
    /// How many stages follow the grid.
    pub stages: usize,
    /// How many points a stage goes around.
    around: usize,
    /// The fewest trades of a point that is chosen.
    min_trades: u64,
}

/// A run: the value of each name, and its trial.
pub type Run = (Vec<Value>, FxTrial);

/// How many runs have their trials made and held at a time, when they are run.
pub const BLOCK: usize = 1_000;

/// `hold`: `{"from", "all"?}`. The runs are tried up to `from`; the places found are tried
/// once from it to the query's `to`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Hold {
    /// Where the stretch held begins, as a period's `from` is kept.
    from: String,
    /// Whether every point of the sample is tried on the stretch held too.
    all: bool,
}

impl Hold {
    fn of(written: &Value, object: &Map<String, Value>) -> Result<Hold, QqlError> {
        let shape = || {
            invalid(
                "hold は {\"from\": \"YYYY-MM-DD\", \"all\": true か false} です（from は期間の from より後で to より前。all は省けて false）",
            )
        };
        let hold = written.as_object().ok_or_else(shape)?;
        if hold
            .keys()
            .any(|key| !["from", "all"].contains(&key.as_str()))
        {
            return Err(shape());
        }
        let from = hold.get("from").and_then(Value::as_str).ok_or_else(shape)?;
        let at = crate::fx::instant(from).ok_or_else(shape)?;
        let end = |key: &str| {
            object
                .get(key)
                .and_then(Value::as_str)
                .and_then(crate::fx::instant)
        };
        // A period not read is refused by the trial itself.
        if let (Some(first), Some(last)) = (end("from"), end("to"))
            && !(first < at && at < last)
        {
            return Err(shape());
        }
        let all = match hold.get("all") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(all)) => *all,
            Some(_) => return Err(shape()),
        };
        Ok(Hold {
            from: crate::fx::jst_text(at),
            all,
        })
    }

    fn canonical(&self) -> Value {
        json!({"from": self.from, "all": self.all})
    }
}

/// What a query tried, read from its canonical form alone (nothing is compiled, so a line
/// of the history is read in no time).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Tried {
    /// The rules as written, the names of `vary` in them, and the frame: what stays the same
    /// when only the values, the ranges, the pairs or the period change.
    pub family: String,
    /// The first runs: the grid, or the points of `sample`.
    pub runs: usize,
    /// The most runs the stages of `refine` or `narrow` added (how many they did add is not
    /// kept).
    pub added_most: usize,
    /// The stretch the runs were tried on.
    searched: (i64, i64),
    /// The stretch held, with `hold`.
    held: Option<(i64, i64)>,
    /// The rules with every number and every name of `vary` taken out ([`shape`]): what a
    /// trial of chosen values (`fx_trial`, `fx_trial_pairs`) of the same rules shares.
    pub shape: String,
}

impl Tried {
    /// What the ledger of tries keeps of it ([`crate::tried`]): every field, and nothing of
    /// the query's text.
    pub fn row(&self) -> Value {
        json!({
            "family": self.family,
            "shape": self.shape,
            "runs": self.runs,
            "added_most": self.added_most,
            "searched": [self.searched.0, self.searched.1],
            "held": self.held.map(|(from, to)| json!([from, to])),
        })
    }

    /// [`Tried::row`] read back; `None` when it is not one.
    pub fn of_row(row: &Value) -> Option<Tried> {
        let stretch = |value: &Value| Some((value[0].as_i64()?, value[1].as_i64()?));
        Some(Tried {
            family: row["family"].as_str()?.to_owned(),
            runs: row["runs"].as_u64()? as usize,
            added_most: row["added_most"].as_u64()? as usize,
            searched: stretch(&row["searched"])?,
            held: match &row["held"] {
                Value::Null => None,
                held => Some(stretch(held)?),
            },
            shape: row["shape"].as_str()?.to_owned(),
        })
    }
}

/// The rules of an FX trial (`frame`, `let`, `long`, `short`) with every number, and every
/// one of `names`, written as `#`: the rules of a search and those of a trial of values
/// chosen from it read the same. Rules that differ only in their numbers are one shape.
pub fn shape(query: &Value, names: &[&str]) -> String {
    fn text(written: &str, names: &[&str], out: &mut String) {
        let chars: Vec<char> = written.chars().collect();
        let mut at = 0;
        while at < chars.len() {
            let c = chars[at];
            if c.is_whitespace() {
                at += 1;
            } else if c.is_ascii_alphabetic() || c == '_' {
                let from = at;
                while at < chars.len()
                    && (chars[at].is_ascii_alphanumeric() || matches!(chars[at], '_' | '.'))
                {
                    at += 1;
                }
                let word: String = chars[from..at].iter().collect();
                if names.contains(&word.as_str()) {
                    out.push('#');
                } else {
                    out.push_str(&word);
                }
            } else if c.is_ascii_digit() {
                while at < chars.len() && (chars[at].is_ascii_digit() || chars[at] == '.') {
                    at += 1;
                }
                // An exponent is of the number.
                if at < chars.len() && matches!(chars[at], 'e' | 'E') {
                    let mut end = at + 1;
                    if end < chars.len() && matches!(chars[end], '+' | '-') {
                        end += 1;
                    }
                    if end < chars.len() && chars[end].is_ascii_digit() {
                        while end < chars.len() && chars[end].is_ascii_digit() {
                            end += 1;
                        }
                        at = end;
                    }
                }
                out.push('#');
            } else {
                out.push(c);
                at += 1;
            }
        }
    }
    fn walk(value: &Value, names: &[&str], out: &mut String) {
        match value {
            // A key that says nothing is a key not written.
            Value::Null => {}
            Value::Number(_) => out.push('#'),
            Value::String(written) => {
                let mut masked = String::new();
                text(written, names, &mut masked);
                // A negative number put where a name was is written in parentheses.
                let masked = masked.replace("(-#)", "#").replace("-#", "#");
                // A name alone (a level, a count of bars) is a number where a value is chosen.
                if masked == "#" {
                    out.push('#');
                } else {
                    out.push('"');
                    out.push_str(&masked);
                    out.push('"');
                }
            }
            Value::Bool(said) => out.push_str(if *said { "true" } else { "false" }),
            Value::Array(items) => {
                out.push('[');
                for item in items {
                    walk(item, names, out);
                    out.push(',');
                }
                out.push(']');
            }
            Value::Object(keys) => {
                out.push('{');
                for (key, of) in keys.iter().filter(|(_, of)| !of.is_null()) {
                    out.push_str(key);
                    out.push(':');
                    walk(of, names, out);
                    out.push(',');
                }
                out.push('}');
            }
        }
    }
    let mut out = String::new();
    for key in ["frame", "let", "long", "short"] {
        out.push_str(key);
        out.push('=');
        walk(&query[key], names, &mut out);
        out.push(';');
    }
    crate::query::hex(&Sha256::digest(out.as_bytes()))
}

/// The period of a successful `fx_trial` or `fx_trial_pairs` of the history and the shape of
/// its rules; `None` when it is not one that can be read.
pub fn trial_shape(query: &Value) -> Option<((i64, i64), String)> {
    if !matches!(query["kind"].as_str(), Some("fx_trial" | "fx_trial_pairs")) {
        return None;
    }
    let when = |value: &Value| value.as_str().and_then(crate::fx::instant);
    Some((
        (when(&query["from"])?, when(&query["to"])?),
        shape(query, &[]),
    ))
}

/// [`Tried`] of a canonical `fx_trial_vary`; `None` when it is not one that can be read.
pub fn tried(query: &Value) -> Option<Tried> {
    if query["kind"] != "fx_trial_vary" {
        return None;
    }
    let when = |value: &Value| value.as_str().and_then(crate::fx::instant);
    let (from, to) = (when(&query["from"])?, when(&query["to"])?);
    let hold = match &query["hold"] {
        Value::Null => None,
        hold => Some(when(&hold["from"])?),
    };
    let names = query["vary"].as_array()?;
    let count = |value: &Value| value.as_u64().map(|n| n as usize);
    let runs = match &query["sample"] {
        Value::Null => names
            .iter()
            .map(|name| name["values"].as_array().map(Vec::len))
            .try_fold(1usize, |all, of| Some(all.saturating_mul(of?)))?,
        sample => count(&sample["runs"])?,
    };
    let added_most = match (&query["refine"], &query["narrow"]) {
        (Value::Null, Value::Null) => 0,
        (refine, Value::Null) => (count(&refine["stages"])? * count(&refine["around"])?)
            .saturating_mul(3usize.saturating_pow(names.len() as u32) - 1),
        (_, narrow) => count(&narrow["stages"])? * count(&narrow["runs"])?,
    };
    let rules = json!({"frame": query["frame"], "let": query["let"], "long": query["long"],
        "short": query["short"]});
    Some(Tried {
        family: crate::query::hex(&Sha256::digest(rules.to_string().as_bytes())),
        runs,
        added_most,
        searched: (from, hold.unwrap_or(to)),
        held: hold.map(|hold| (hold, to)),
        shape: shape(
            query,
            &names
                .iter()
                .filter_map(|name| name["name"].as_str())
                .collect::<Vec<_>>(),
        ),
    })
}

/// What the history says was tried before a query, of its family (the Service counts it).
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Before {
    /// The different queries of the family that ran.
    pub queries: usize,
    /// Their first runs, and the most their stages added.
    pub runs: usize,
    pub added_most: usize,
    /// The lines of the history that could not be read (they may be of the family).
    pub lines_unreadable: usize,
    /// With `hold`: the queries whose runs were tried on days of the stretch this query
    /// holds, and those that held days of it.
    pub searched: usize,
    pub held: usize,
    /// With `hold`: the trials of chosen values (`fx_trial`, `fx_trial_pairs`) of rules of
    /// the same shape whose period has days of the stretch this query holds.
    pub trials: usize,
    /// The latest end of the periods the earlier queries of the same shape saw (searched,
    /// held, or tried with chosen values): after it, the history holds no look.
    pub seen_to: Option<i64>,
}

impl Before {
    fn saw(&mut self, to: i64) {
        self.seen_to = Some(self.seen_to.map_or(to, |seen| seen.max(to)));
    }

    /// The first day no earlier query of the same shape saw, and the days from it to the
    /// end of the period of `own`: none when the earlier ones saw to that end.
    pub fn unseen(&self, own: &Tried) -> Option<(String, i64)> {
        let to = own.held.map_or(own.searched.1, |held| held.1);
        let from = self
            .seen_to
            .map_or(own.searched.0, |seen| seen.max(own.searched.0));
        (from < to).then(|| crate::fx::days_from(from, to))
    }

    /// Counts `earlier`, a query of the family of `own`.
    pub fn add(&mut self, own: &Tried, earlier: &Tried) {
        self.queries += 1;
        self.runs += earlier.runs;
        self.added_most += earlier.added_most;
        self.add_looks(own, earlier);
    }

    /// Counts what `earlier`, a search over rules of the shape of `own` (its family, or the
    /// same rules with other names varied), saw of the stretch `own` holds.
    pub fn add_looks(&mut self, own: &Tried, earlier: &Tried) {
        self.saw(earlier.held.map_or(earlier.searched.1, |held| held.1));
        if let Some(held) = own.held {
            let meets = |other: (i64, i64)| other.0 < held.1 && held.0 < other.1;
            self.searched += usize::from(meets(earlier.searched));
            self.held += usize::from(earlier.held.is_some_and(meets));
        }
    }

    /// Counts a trial of chosen values over `period` whose rules are of the shape of `own`.
    pub fn add_trial(&mut self, own: &Tried, period: (i64, i64)) {
        self.saw(period.1);
        if let Some(held) = own.held {
            self.trials += usize::from(period.0 < held.1 && held.0 < period.1);
        }
    }
}

pub struct FxTrialVary {
    pub id: String,
    pub canonical: Value,
    /// The names varied, in the order written.
    pub names: Vec<String>,
    /// The values of each run (one of each name). The later name turns faster. Their trials
    /// are made a block ([`BLOCK`]) at a time when they are run ([`FxTrialVary::block`]): a
    /// trial is some tens to hundreds of KB, and a sweep is thousands of runs.
    pub points: Vec<Vec<Value>>,
    /// The trial of the first run (what every run's pair and frame are).
    pub first: FxTrial,
    /// The runs of the first block as made when the query was read (every run is made then,
    /// to refuse before anything runs what cannot be made; only these are kept), until they
    /// are taken.
    made: std::sync::Mutex<Vec<Run>>,
    /// Whether the runs are the points of `sample`, not a grid.
    pub sampled: bool,
    /// The stages after the grid, when asked for.
    pub refine: Option<Refine>,
    /// The most runs of the query: the grid's, and every stage of `refine` at its largest.
    pub max_runs: usize,
    /// Whether the answer has `run_days`: each run's trades by the trading day.
    pub days: bool,
    /// Whether a row says `day_ratio` too.
    pub daily: bool,
    /// `roll`: the runs chosen stretch by stretch from the days before, when asked for.
    pub roll: Option<Roll>,
    /// `chance`: how many runs would say as much by chance alone, when asked for.
    pub chance: Option<Chance>,
    /// `effects`: what each name of a `sample` does to a column of the runs, when asked for.
    pub effects: Option<Effects>,
    /// `narrow`: the stages of more points around the places of a `sample` that did well,
    /// when asked for.
    pub narrow: Option<Narrow>,
    /// `hold`: the last stretch of the period, kept from the search and tried once at the
    /// end on the places `narrow` found, when asked for.
    pub hold: Option<Hold>,
    /// With `hold`: the `fx_trial` of the stretch held, one of each of `bases`.
    held_bases: Vec<Map<String, Value>>,
    /// What the history says was tried before, when the Service counted it.
    pub before: Option<Before>,
    /// With `auto`: what was decided for the asker (the names, their ranges, what was left
    /// out), said first in the answer.
    pub auto: Option<Value>,
    /// The ranges of the names, with `sample`.
    ranges: Vec<Range>,
    /// The seed of `sample` (0 without one).
    seed: u64,
    /// With `assets`: the assets the runs are tried on, each run on every one of them and
    /// its row what they say together. Empty for a query of one `asset`.
    pub assets: Vec<String>,
    /// The `fx_trial` every run is, before the names are given their values: one of each
    /// of `assets` (`runs` are the first's), or the one of `asset`.
    bases: Vec<Map<String, Value>>,
    /// Whether every value written for a name is a whole number: its values between are too.
    whole: Vec<bool>,
}

impl FxTrialVary {
    /// Whether the runs are read by the trading day (`days` or `roll`).
    pub fn by_day(&self) -> bool {
        self.days || self.summed() || self.daily
    }

    /// Whether the rows begin with `stage`: more runs are made from the rows before them
    /// (`refine` or `narrow`).
    pub fn staged(&self) -> bool {
        self.refine.is_some() || self.narrow.is_some()
    }

    /// The most stages after the first runs.
    pub fn stages(&self) -> usize {
        self.refine
            .map(|refine| refine.stages)
            .or(self.narrow.map(|narrow| narrow.stages))
            .unwrap_or(0)
    }

    /// Whether each run's trades are kept summed by the trading day (`roll` or `chance`).
    fn summed(&self) -> bool {
        self.roll.is_some() || self.chance.is_some()
    }

    /// What a run's row says after its values.
    pub fn said(&self) -> &'static [&'static str] {
        said_of(!self.assets.is_empty(), self.daily)
    }

    /// The runs of the values `points` on the `at`-th of `assets` (0 for a query of one
    /// `asset`): a block of the runs, made to be run and dropped. The first block of the
    /// query's own runs on the first asset is the one made when the query was read, once.
    pub fn block(&self, at: usize, points: &[Vec<Value>]) -> Result<Vec<Run>, QqlError> {
        if at == 0 {
            let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
            if made.len() == points.len()
                && made.iter().zip(points).all(|(run, point)| run.0 == *point)
            {
                return Ok(std::mem::take(&mut *made));
            }
        }
        make_all(points.len(), Helpers::Lanes, |i| {
            let chosen = &points[i];
            Ok((
                chosen.clone(),
                FxTrialVary::trial(&self.bases[at], &self.names, chosen)?,
            ))
        })
    }

    /// Every run of the query with its trial, at once: for a few runs (a sweep makes them a
    /// [`BLOCK`] at a time).
    pub fn runs(&self) -> Result<Vec<Run>, QqlError> {
        self.block(0, &self.points)
    }

    /// [`FxTrialVary::block`] of the stretch held.
    pub fn block_held(&self, at: usize, points: &[Vec<Value>]) -> Result<Vec<Run>, QqlError> {
        make_all(points.len(), Helpers::Lanes, |i| {
            let chosen = &points[i];
            Ok((
                chosen.clone(),
                FxTrialVary::trial(&self.held_bases[at], &self.names, chosen)?,
            ))
        })
    }

    /// The trial of the run that gives the names the values `chosen` on the first asset (a
    /// sweep of [`crate::fx_sweep`] makes its runs from its numbers, not from `points`).
    pub(crate) fn trial_of(&self, chosen: &[Value]) -> Result<FxTrial, QqlError> {
        FxTrialVary::trial(&self.bases[0], &self.names, chosen)
    }

    /// The trial of the run that gives the names the values `chosen`.
    fn trial(
        base: &Map<String, Value>,
        names: &[String],
        chosen: &[Value],
    ) -> Result<FxTrial, QqlError> {
        let texts: BTreeMap<String, String> = names
            .iter()
            .zip(chosen)
            .map(|(name, value)| (name.clone(), value.to_string()))
            .collect();
        let mut one = base.clone();
        for key in RULES {
            if let Some(rules) = one.get_mut(key) {
                put(rules, &texts);
            }
        }
        if let Some(hours) = one.get_mut("hours") {
            put_times(hours, &texts)?;
        }
        crate::fx_trial::compile(&Value::Object(one))
    }
}

/// Where the helpers of [`make_all`] come from.
#[derive(Clone, Copy)]
enum Helpers {
    /// The job's free rooms ([`schedule::lanes`]): none outside a job or when no room is free,
    /// and then the trials are made on the one thread.
    Lanes,
    /// Plain threads, for the work done before a job is queued (it has no rooms yet).
    Plain,
}

/// The most threads beside its own that [`make_all`] works on.
const MAKE_HELPERS: usize = 3;

/// Fewer trials than this are made on the one thread: a thread costs more than it saves.
const MAKE_PARALLEL_FROM: usize = 64;

/// How many plain threads beside its own [`make_all`] starts when it wants `extra`: at most
/// the rooms of the host less the one it stands in (`QRP_ROOMS` or the logical CPUs − 1), so
/// that the work done before a job is queued does not start more threads than the rooms a job
/// itself would use. These threads are not counted by the scheduler: the bound is theirs.
fn plain_threads(extra: usize, rooms: usize) -> usize {
    extra.min(rooms.saturating_sub(1))
}

/// `make(0)`, `make(1)`, … `make(count - 1)` in that order, the runs of a range on one thread
/// each. The trials of a sweep are made one from another's values and share nothing but the
/// programs kept ([`crate::fx_search`]), and making one is most of what a sweep of a few
/// thousand runs costs before its trials run. The answer is the sequential one: the same
/// trials in the same order, and the first of the failures (by place) when there are some.
fn make_all<T: Send>(
    count: usize,
    helpers: Helpers,
    make: impl Fn(usize) -> Result<T, QqlError> + Sync,
) -> Result<Vec<T>, QqlError> {
    let extra = if count < MAKE_PARALLEL_FROM {
        0
    } else {
        MAKE_HELPERS
    };
    let lanes = match helpers {
        Helpers::Lanes => schedule::lanes(extra),
        Helpers::Plain => Vec::new(),
    };
    let threads = match helpers {
        Helpers::Lanes => lanes.len(),
        Helpers::Plain => plain_threads(extra, schedule::parallel_limit()),
    };
    if threads == 0 {
        return (0..count).map(&make).collect();
    }
    let parts = threads + 1;
    let size = count.div_ceil(parts);
    let at = |part: usize| (part * size).min(count)..((part + 1) * size).min(count);
    let make = &make;
    let mut lanes = lanes.into_iter();
    let made: Vec<Result<Vec<T>, QqlError>> = std::thread::scope(|scope| {
        let spawned: Vec<_> = (1..parts)
            .map(|part| {
                let (range, lane) = (at(part), lanes.next());
                scope.spawn(move || {
                    let work = move || range.map(make).collect::<Result<Vec<T>, _>>();
                    match lane {
                        Some(lane) => lane.run(work),
                        None => work(),
                    }
                })
            })
            .collect();
        let mut made = vec![at(0).map(make).collect::<Result<Vec<T>, _>>()];
        made.extend(spawned.into_iter().map(|thread| {
            thread
                .join()
                .unwrap_or_else(|e| std::panic::resume_unwind(e))
        }));
        made
    });
    let mut all = Vec::with_capacity(count);
    for part in made {
        all.extend(part?);
    }
    Ok(all)
}

/// Reads `refine`: `{"by"?, "stages"?, "around"?, "min_trades"?}`.
///
/// `said` is what a row says; a query with `assets` (`together`) is chosen by `sum_return`
/// when `by` is left out, as its rows have no pips.
fn refine_of(written: &Value, said: &[&str], together: bool) -> Result<Refine, QqlError> {
    let default = if together { "sum_return" } else { "sum_pips" };
    let shape = || {
        invalid(format!(
            "refine は {{\"by\": 列の名前, \"stages\": 1〜{MAX_STAGES}, \"around\": 1〜{MAX_AROUND}, \"min_trades\": 0以上の整数}} です（どれも省ける。既定は {default}・2・3・20）"
        ))
    };
    let object = written.as_object().ok_or_else(shape)?;
    if object
        .keys()
        .any(|key| !["by", "stages", "around", "min_trades"].contains(&key.as_str()))
    {
        return Err(shape());
    }
    let count = |key: &str, default: u64, most: u64| -> Result<u64, QqlError> {
        match object.get(key) {
            None => Ok(default),
            Some(value) => value
                .as_u64()
                .filter(|n| (1..=most).contains(n))
                .ok_or_else(shape),
        }
    };
    let by = match object.get("by") {
        None => default,
        Some(by) => by.as_str().ok_or_else(shape)?,
    };
    let by = said
        .iter()
        .position(|said| *said == by)
        .ok_or_else(|| invalid(format!("refine の by は {} のどれかです", said.join("・"))))?;
    Ok(Refine {
        by,
        stages: count("stages", 2, MAX_STAGES as u64)? as usize,
        around: count("around", 3, MAX_AROUND as u64)? as usize,
        min_trades: match object.get("min_trades") {
            None => 20,
            Some(value) => value.as_u64().ok_or_else(shape)?,
        },
    })
}

fn invalid(message: impl Into<String>) -> QqlError {
    QqlError::new("QQL_INVALID_QUERY", message)
}

/// Every word the rules of a query read or name (the `let` names and the identifiers of the
/// texts), so a name made for a number takes none of them.
pub(crate) fn words(query: &Map<String, Value>) -> Vec<String> {
    fn of(value: &Value, names: bool, out: &mut Vec<String>) {
        match value {
            Value::String(text) => out.extend(
                text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .filter(|word| !word.is_empty())
                    .map(str::to_owned),
            ),
            Value::Object(map) => {
                for (key, value) in map {
                    if names {
                        out.push(key.clone());
                    }
                    of(value, names, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for key in RULES {
        if let Some(rules) = query.get(key) {
            // The keys of `let` are names; those of a side are its rules.
            of(rules, key == "let", &mut out);
        }
    }
    out
}

/// The keys of an `fx_trial` that hold the rules' expressions.
const RULES: [&str; 3] = ["let", "long", "short"];

/// `value` with every bare name of `chosen` in its texts replaced by the name's value. A text
/// that is a name alone becomes the number itself (`"stop_loss": "width"`: a width is a
/// number, or an expression over the bars, and a number in a text is neither).
///
/// A whole number stays whole: a count (`"max_bars": "held"`) is not a number with a point.
pub(crate) fn put(value: &mut Value, chosen: &BTreeMap<String, String>) {
    match value {
        Value::String(text) => match chosen.get(text.trim()) {
            Some(number) => match (number.parse::<i64>(), number.parse::<f64>()) {
                (Ok(whole), _) => *value = json!(whole),
                (_, Ok(number)) => *value = json!(number),
                _ => *text = crate::expr::substitute(text, chosen),
            },
            None => *text = crate::expr::substitute(text, chosen),
        },
        Value::Object(map) => map.values_mut().for_each(|v| put(v, chosen)),
        _ => {}
    }
}

/// `hours` with every time that is a name of `chosen` alone replaced by the time of the
/// name's value: the minutes since 00:00 on the clock of the hours (Japan's, or their
/// `zone`'s; `570` is `09:30`), a whole number of 0 to 1439.
fn put_times(value: &mut Value, chosen: &BTreeMap<String, String>) -> Result<(), QqlError> {
    match value {
        Value::String(text) => {
            if let Some((name, minutes)) = chosen.get_key_value(text.trim()) {
                let minutes = minutes
                    .parse::<u32>()
                    .ok()
                    .filter(|minutes| *minutes < 1440)
                    .ok_or_else(|| {
                        invalid(format!(
                            "hours の時刻に書いた vary の {name} の値は、その hours の時計（zone が無ければ日本時間）の0時からの分（0〜1439 の整数。570 が 09:30）です: {minutes}"
                        ))
                    })?;
                *text = format!("{:02}:{:02}", minutes / 60, minutes % 60);
            }
        }
        Value::Array(items) => {
            for item in items {
                put_times(item, chosen)?;
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                put_times(item, chosen)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Whether a time of `hours` is one of `names` alone.
fn names_a_time(value: &Value, names: &[String]) -> bool {
    match value {
        Value::String(text) => names.iter().any(|name| name == text.trim()),
        Value::Array(items) => items.iter().any(|item| names_a_time(item, names)),
        Value::Object(map) => map.values().any(|item| names_a_time(item, names)),
        _ => false,
    }
}

/// `sample`: `{"runs", "seed"?}`. The runs are points spread evenly over the ranges of the
/// names (a Halton sequence, turned by `seed`): every name moves in every run, so what two
/// names do together shows without the product of their values.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Sample {
    pub(crate) runs: usize,
    pub(crate) seed: u64,
}

/// The primes the names' places in a point are counted in.
const PRIMES: [u64; MAX_AXES] = [2, 3, 5, 7, 11, 13];

impl Sample {
    fn of(written: &Value) -> Result<Sample, QqlError> {
        let shape = || {
            invalid(format!(
                "sample は {{\"runs\": 2〜{MAX_RUNS}, \"seed\": 0以上の整数}} です（seed は省くと 1。同じ seed は同じ点）"
            ))
        };
        let object = written.as_object().ok_or_else(shape)?;
        if object.keys().any(|key| key != "runs" && key != "seed") {
            return Err(shape());
        }
        let runs = object
            .get("runs")
            .and_then(Value::as_u64)
            .filter(|runs| (2..=MAX_RUNS as u64).contains(runs))
            .ok_or_else(shape)? as usize;
        let seed = match object.get("seed") {
            None => 1,
            Some(seed) => seed.as_u64().ok_or_else(shape)?,
        };
        Ok(Sample { runs, seed })
    }

    fn canonical(&self) -> Value {
        json!({"runs": self.runs, "seed": self.seed})
    }

    /// The points over `ranges`, in the order made, a point of the same values once.
    pub(crate) fn points(&self, ranges: &[Range]) -> Vec<Vec<Value>> {
        use crate::fx_trial_narrow::{place, turn};
        let turns: Vec<f64> = (0..ranges.len())
            .map(|axis| turn(self.seed, axis))
            .collect();
        let mut seen = std::collections::HashSet::new();
        (1..=self.runs as u64)
            .map(|at| -> Vec<Value> {
                ranges
                    .iter()
                    .enumerate()
                    .map(|(axis, range)| range.at((place(at, PRIMES[axis]) + turns[axis]).fract()))
                    .collect()
            })
            .filter(|of| {
                seen.insert(point(
                    &of.iter()
                        .map(|v| v.as_f64().unwrap_or(f64::NAN))
                        .collect::<Vec<_>>(),
                ))
            })
            .collect()
    }
}

/// A name's range with `sample`: `{"name", "from", "to", "whole"?, "step"?, "scale"?}`.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Range {
    pub(crate) name: String,
    from: f64,
    to: f64,
    /// Whether the values are whole numbers.
    whole: bool,
    /// The values are `from` and so many steps on, when written.
    step: Option<f64>,
    /// Whether the values are spread by their ratio (`"scale": "log"`), not their difference.
    log: bool,
}

impl Range {
    pub(crate) fn of(name: &str, axis: &Map<String, Value>) -> Result<Range, QqlError> {
        let shape = || {
            invalid(format!(
                "sample を書いたときの vary の {name} は {{\"name\", \"from\": 数, \"to\": from より大きい数, \"whole\": true か false, \"step\": 0より大きい数, \"scale\": \"linear\" か \"log\"}} です（whole・step・scale は省ける。log は from が0より大きいとき）"
            ))
        };
        if axis
            .keys()
            .any(|key| !["name", "from", "to", "whole", "step", "scale"].contains(&key.as_str()))
        {
            return Err(shape());
        }
        let number = |key: &str| {
            axis.get(key)
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
        };
        let (from, to) = (
            number("from").ok_or_else(shape)?,
            number("to").ok_or_else(shape)?,
        );
        let whole = match axis.get("whole") {
            None => false,
            Some(Value::Bool(whole)) => *whole,
            Some(_) => return Err(shape()),
        };
        let step = match axis.get("step") {
            None => None,
            Some(_) => Some(
                number("step")
                    .filter(|step| *step > 0.0)
                    .ok_or_else(shape)?,
            ),
        };
        let log = match axis.get("scale").map(Value::as_str) {
            None | Some(Some("linear")) => false,
            Some(Some("log")) => true,
            Some(_) => return Err(shape()),
        };
        if from >= to
            || (log && from <= 0.0)
            || (whole && (from.fract() != 0.0 || to.fract() != 0.0))
        {
            return Err(shape());
        }
        Ok(Range {
            name: name.to_owned(),
            from,
            to,
            whole,
            step,
            log,
        })
    }

    pub(crate) fn canonical(&self) -> Value {
        let mut out = json!({"name": self.name, "from": self.from, "to": self.to,
            "whole": self.whole, "scale": if self.log { "log" } else { "linear" }});
        if let Some(step) = self.step {
            out["step"] = json!(step);
        }
        out
    }

    /// Whether the values are whole numbers.
    pub(crate) fn is_whole(&self) -> bool {
        self.whole
    }

    /// How far through the range `value` is (0 to 1).
    pub(crate) fn share(&self, value: f64) -> f64 {
        let share = if self.log {
            (value / self.from).ln() / (self.to / self.from).ln()
        } else {
            (value - self.from) / (self.to - self.from)
        };
        share.clamp(0.0, 1.0)
    }

    /// The value `share` (0 to 1) of the way through the range.
    pub(crate) fn at(&self, share: f64) -> Value {
        let mut value = if self.log {
            self.from * (self.to / self.from).powf(share)
        } else {
            self.from + (self.to - self.from) * share
        };
        if let Some(step) = self.step {
            value = self.from + ((value - self.from) / step).round() * step;
        }
        if self.whole {
            value = value.round();
        }
        let value = value.clamp(self.from, self.to);
        if value.fract() == 0.0 && (self.whole || self.step.is_some()) {
            json!(value as i64)
        } else {
            json!(value)
        }
    }
}

/// Checks the query and names the trial of each run.
pub fn compile(query: &Value) -> Result<FxTrialVary, QqlError> {
    // `auto`: the names, their ranges and the search are written out first, and the sweep is
    // that of the query written out.
    if let Some((written_out, decided)) = crate::fx_trial_auto::expand(query)? {
        let mut vary = compile(&written_out)?;
        vary.auto = Some(decided);
        return Ok(vary);
    }
    let object = query
        .as_object()
        .ok_or_else(|| invalid("query はオブジェクトです"))?;
    if let Some(key) = NOT_TAKEN
        .iter()
        .find(|key| object.get(**key).is_some_and(|v| !v.is_null()))
    {
        return Err(invalid(format!(
            "fx_trial_vary に {key} は書けません（規則は let・long・short に書きます。取引の一覧と表は、値を決めた fx_trial で見ます）"
        )));
    }
    let shape = || {
        invalid(format!(
            "vary は {{\"name\": 名前, \"values\": [数, …]}} の並びです（1〜{MAX_AXES}個。values は2個以上の数。sample を書いたときは {{\"name\", \"from\", \"to\"}} の範囲）"
        ))
    };
    let axes = object
        .get("vary")
        .and_then(Value::as_array)
        .filter(|axes| !axes.is_empty() && axes.len() <= MAX_AXES)
        .ok_or_else(shape)?;
    let lets = object.get("let").and_then(Value::as_object);
    // `sample`: the runs are points spread over the ranges of the names, not a grid.
    let sample = match object.get("sample") {
        None | Some(Value::Null) => None,
        Some(written) => Some(Sample::of(written)?),
    };
    let mut names: Vec<String> = Vec::new();
    let mut values: Vec<&Vec<Value>> = Vec::new();
    let mut ranges: Vec<Range> = Vec::new();
    let mut total = 1usize;
    static NONE: Vec<Value> = Vec::new();
    for axis in axes {
        let axis = axis.as_object().ok_or_else(shape)?;
        let name = axis.get("name").and_then(Value::as_str).ok_or_else(shape)?;
        let of = if sample.is_some() {
            ranges.push(Range::of(name, axis)?);
            &NONE
        } else {
            if axis.len() != 2 {
                return Err(shape());
            }
            axis.get("values")
                .and_then(Value::as_array)
                .filter(|of| {
                    of.len() >= 2 && of.iter().all(|v| v.as_f64().is_some_and(f64::is_finite))
                })
                .ok_or_else(shape)?
        };
        if let Some(refusal) = crate::fx_search::name_refusal("vary", name) {
            return Err(refusal);
        }
        if lets.is_some_and(|lets| lets.contains_key(name)) {
            return Err(invalid(format!(
                "vary の {name} は let にもあります（vary の名前は let に書かず、式の中で読むだけにします）"
            )));
        }
        if names.iter().any(|n| n == name) {
            return Err(invalid(format!("vary に {name} が2回あります")));
        }
        if of.len() > MAX_RUNS {
            return Err(QqlError::new(
                "QQL_TOO_LARGE",
                format!(
                    "vary の {name} の値が{}個で、上限の{MAX_RUNS}通りを超えます",
                    of.len()
                ),
            ));
        }
        // Numbers by what they are worth: `1` and `1.0` are one value (the same trial twice).
        let worth = |value: &Value| match value.as_f64() {
            Some(number) => format!("n{}", (number + 0.0).to_bits()),
            None => format!("t{value}"),
        };
        let mut seen = std::collections::BTreeSet::new();
        if !of.iter().all(|value| seen.insert(worth(value))) {
            return Err(invalid(format!("vary の {name} に同じ値が2回あります")));
        }
        total = total.saturating_mul(of.len().max(1));
        names.push(name.to_owned());
        values.push(of);
    }
    // The points of `sample`, each once (whole numbers bring points together).
    let points: Option<Vec<Vec<Value>>> = sample.map(|sample| sample.points(&ranges));
    if let Some(points) = &points {
        total = points.len();
        if total < 2 {
            return Err(invalid(
                "sample の点が2つに足りません（範囲が狭すぎます。from と to を広げます）",
            ));
        }
    }
    if total > MAX_RUNS {
        return Err(QqlError::new(
            "QQL_TOO_LARGE",
            format!("vary の組み合わせが{total}通りで、上限の{MAX_RUNS}通りを超えます"),
        ));
    }
    // With `assets`, every run is tried on each of them, and its row is what they say
    // together.
    let together = match object.get("assets") {
        None | Some(Value::Null) => {
            if object.get("hours_by_asset").is_some_and(|v| !v.is_null()) {
                return Err(invalid(
                    "hours_by_asset は assets と一緒に書きます（asset が1つなら hours に書きます）",
                ));
            }
            None
        }
        Some(_) if object.get("asset").is_some_and(|v| !v.is_null()) => {
            return Err(invalid(
                "asset と assets は一緒に書けません（複数のペアをまとめるなら assets だけを書きます）",
            ));
        }
        Some(_) => Some(crate::fx_trial_pairs::written(object)?),
    };
    // `narrow` or `effects` without a `by` reads `day_ratio`, so the days are kept for it.
    let by_left_out = ["narrow", "effects"].iter().any(|key| {
        object
            .get(*key)
            .and_then(Value::as_object)
            .is_some_and(|written| !written.contains_key("by"))
    });
    let daily = match object.get("daily") {
        None | Some(Value::Null) => by_left_out,
        Some(Value::Bool(daily)) => *daily,
        Some(_) => return Err(invalid("daily は true か false です")),
    };
    let said = said_of(together.is_some(), daily);
    let refine = match object.get("refine") {
        None | Some(Value::Null) => None,
        Some(written) => Some(refine_of(written, said, together.is_some())?),
    };
    // A stage goes around each point with the values between it and its neighbours: three
    // values a name at most, less the point itself.
    let max_runs = refine.map_or(total, |refine| {
        let about = 3usize.pow(names.len() as u32) - 1;
        total.saturating_add(refine.stages * refine.around * about)
    });
    if max_runs > MAX_RUNS {
        return Err(QqlError::new(
            "QQL_TOO_LARGE",
            format!(
                "vary の{total}通りと refine の段（多くて{}通り）で、上限の{MAX_RUNS}通りを超えます",
                max_runs - total
            ),
        ));
    }
    if sample.is_some() && (refine.is_some() || object.get("roll").is_some_and(|v| !v.is_null())) {
        return Err(invalid(
            "sample は refine・roll と一緒に書けません（どちらも格子の隣の点を使います。散らした点には隣がありません）",
        ));
    }
    let days = match object.get("days") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(days)) => *days,
        Some(_) => return Err(invalid("days は true か false です")),
    };
    let roll = match object.get("roll") {
        None | Some(Value::Null) => None,
        Some(written) => Some(Roll::of(written, together.is_some())?),
    };
    if roll.is_some() && refine.is_some() {
        return Err(invalid(
            "roll と refine は一緒に書けません（refine は期間の全部を見て通りを足すので、前の区間だけで選ぶ roll には使えません。roll は vary の格子の中から選びます）",
        ));
    }
    let chance = match object.get("chance") {
        None | Some(Value::Null) => None,
        Some(written) => Some(Chance::of(written, together.is_some())?),
    };
    if chance.is_some() && refine.is_some() {
        return Err(invalid(
            "chance と refine は一緒に書けません（引き直しは「結果を見て良い所の周りに通りを足す」手順を再現しないので、足した通りを入れると偶然の側が小さく出ます。chance は vary の格子で数えます）",
        ));
    }
    let effects = match object.get("effects") {
        None | Some(Value::Null) => None,
        Some(_) if sample.is_none() => {
            return Err(invalid(
                "effects は sample と一緒に書きます（散らした点を名前の値で区切って読む数字です。格子は runs の行をそのまま並べて読めます）",
            ));
        }
        Some(written) => Some(Effects::of(written, said)?),
    };
    let narrow = match (object.get("narrow"), sample) {
        (None | Some(Value::Null), _) => None,
        (Some(_), None) => {
            return Err(invalid(
                "narrow は sample と一緒に書きます（散らした点の良い所の周りに点を足します。格子には refine があります）",
            ));
        }
        (Some(written), Some(_)) => {
            // `min_trades` left out: two trades a month of the period searched, 20 at least
            // (a count that does not follow the period reads a corner with a few trades as
            // a place on a long one).
            let when =
                |value: Option<&Value>| value.and_then(Value::as_str).and_then(crate::fx::instant);
            let end = when(object.get("hold").and_then(|hold| hold.get("from")))
                .or(when(object.get("to")));
            let months = match (when(object.get("from")), end) {
                (Some(from), Some(to)) if from < to => {
                    (to - from) as f64 / (30.4375 * 86_400.0 * 1e6)
                }
                _ => 0.0,
            };
            let least = ((2.0 * months).ceil() as u64).max(20);
            Some(Narrow::of(written, said, total, MAX_RUNS, least)?)
        }
    };
    if narrow.is_some() && chance.is_some() {
        return Err(invalid(
            "chance と narrow は一緒に書けません（引き直しは「結果を見て良い所の周りに通りを足す」手順を再現しないので、足した通りを入れると偶然の側が小さく出ます。chance は sample の点だけで数えます）",
        ));
    }
    let hold = match (object.get("hold"), narrow) {
        (None | Some(Value::Null), _) => None,
        (Some(_), None) => {
            return Err(invalid(
                "hold は narrow と一緒に書きます（narrow が見つけた良い所を、探すのに使わなかった期間で確かめます）",
            ));
        }
        (Some(_), Some(_)) if days || roll.is_some() => {
            return Err(invalid(
                "hold は days・roll と一緒に書けません（日ごとの表は探した期間と確かめる期間が混ざります。値を決めた fx_trial で見ます）",
            ));
        }
        (Some(written), Some(_)) => Some(Hold::of(written, object)?),
    };
    let max_runs = narrow.map_or(max_runs, |narrow| {
        total
            .saturating_add(narrow.stages * narrow.runs)
            .saturating_add(match &hold {
                None => 0,
                Some(hold) if hold.all => narrow.around + total,
                Some(_) => narrow.around,
            })
    });
    if max_runs > MAX_RUNS {
        return Err(QqlError::new(
            "QQL_TOO_LARGE",
            format!(
                "sample の{total}通りと narrow の段・hold の確かめ（多くて{}通り）で、上限の{MAX_RUNS}通りを超えます",
                max_runs - total
            ),
        ));
    }
    let whole: Vec<bool> = values
        .iter()
        .map(|of| of.iter().all(|v| v.is_i64() || v.is_u64()))
        .collect();
    let mut base = object.clone();
    base.remove("vary");
    base.remove("sample");
    base.remove("refine");
    base.remove("days");
    base.remove("daily");
    base.remove("roll");
    base.remove("chance");
    base.remove("effects");
    base.remove("narrow");
    base.remove("hold");
    // With `hold`: the runs end where the stretch held begins.
    // Nothing of the stretch held is read by them (`until`): a position or an order still
    // open where it begins is left open, as at the end of the data, so that no bar of the
    // stretch held tells in a number the search chooses by.
    let whole_to = base.get("to").cloned();
    let whole_until = base.get("until").cloned();
    if let Some(hold) = &hold {
        base.insert("to".into(), json!(hold.from));
        base.insert("until".into(), json!(hold.from));
    }
    base.insert("kind".into(), json!("fx_trial"));
    // No list of trades is read: the least the trial takes.
    base.insert("limit".into(), json!(1));
    base.remove("assets");
    base.remove("hours_by_asset");
    // `hours` whose times are names of `vary` is kept as written: a run's is not the query's.
    let timed = object
        .get("hours")
        .filter(|hours| names_a_time(hours, &names))
        .cloned();
    let common_hours = match &timed {
        Some(written) => Some(written.clone()),
        None => crate::fx_trial::hours_written(object.get("hours").unwrap_or(&Value::Null))?,
    };
    let assets: Vec<String> = together
        .iter()
        .flat_map(|(pairs, _)| pairs.iter().map(|pair| crate::fx::minute_asset_of(pair)))
        .collect();
    let bases: Vec<Map<String, Value>> = if assets.is_empty() {
        vec![base]
    } else {
        assets
            .iter()
            .map(|asset| {
                let mut one = base.clone();
                one.insert("asset".into(), json!(asset));
                if let Some(hours) = together
                    .as_ref()
                    .and_then(|(_, own)| own.as_ref())
                    .and_then(|own| own.get(asset))
                {
                    one.insert("hours".into(), hours.clone());
                }
                one
            })
            .collect()
    };
    let held_bases: Vec<Map<String, Value>> = match &hold {
        None => Vec::new(),
        Some(hold) => bases
            .iter()
            .map(|base| {
                let mut held = base.clone();
                held.insert("from".into(), json!(hold.from));
                held.insert("to".into(), whole_to.clone().unwrap_or(Value::Null));
                held.insert("until".into(), whole_until.clone().unwrap_or(Value::Null));
                held
            })
            .collect(),
    };
    let base = &bases[0];
    // Every run's trial is made on its own (the later name turns faster), so they are made on
    // a few threads at once and come back in the runs' order.
    let chosen_of = |run: usize| -> Vec<Value> {
        match &points {
            Some(points) => points[run].clone(),
            None => {
                // The later name turns faster.
                let mut rest = run;
                let mut picks = vec![0usize; names.len()];
                for (axis, of) in values.iter().enumerate().rev() {
                    picks[axis] = rest % of.len();
                    rest /= of.len();
                }
                picks
                    .iter()
                    .enumerate()
                    .map(|(axis, pick)| values[axis][*pick].clone())
                    .collect()
            }
        }
    };
    // Every run is made here, so that one that cannot be made is refused before anything
    // runs (the first of them, by place); a block at a time, and only the first block's are
    // kept (the others are made again when they are run).
    let mut runs: Vec<Run> = Vec::new();
    for from in (0..total).step_by(BLOCK) {
        let block = make_all(BLOCK.min(total - from), Helpers::Plain, |run| {
            let chosen = chosen_of(from + run);
            let trial = FxTrialVary::trial(base, &names, &chosen)?;
            Ok((chosen, trial))
        })?;
        if from == 0 {
            runs = block;
        }
    }
    let all_points: Vec<Vec<Value>> = (0..total).map(chosen_of).collect();
    // A name no expression reads would make the same trial many times over.
    for (axis, name) in names.iter().enumerate() {
        let same = match &points {
            // The first point with the name's value of another point, the others its own.
            Some(points) => {
                let Some(other) = points.iter().find(|point| point[axis] != points[0][axis]) else {
                    continue;
                };
                let mut moved = points[0].clone();
                moved[axis] = other[axis].clone();
                FxTrialVary::trial(base, &names, &moved)?.id == runs[0].1.id
            }
            None => {
                let step: usize = values[axis + 1..].iter().map(|of| of.len()).product();
                let other = match runs.get(step) {
                    Some(run) => run.1.id.clone(),
                    None => FxTrialVary::trial(base, &names, &all_points[step])?.id,
                };
                runs[0].1.id == other
            }
        };
        if same {
            return Err(invalid(format!(
                "vary の {name} を読む式が let・long・short にありません"
            )));
        }
    }
    // Every asset takes the rules: what one of them refuses is refused before anything runs.
    for other in &bases[1..] {
        FxTrialVary::trial(other, &names, &runs[0].0)?;
    }
    let mut canonical =
        runs[0].1.canonical.as_object().cloned().ok_or_else(|| {
            QqlError::new("QQL_INTERNAL", "fx_trial の正規形がオブジェクトでない")
        })?;
    for key in NOT_TAKEN {
        canonical.remove(key);
    }
    // The rules as written (the names of `vary` in them), not one run's.
    for key in RULES {
        match object.get(key) {
            Some(written) if !written.is_null() => canonical.insert(key.into(), written.clone()),
            _ => canonical.remove(key),
        };
    }
    canonical.insert("kind".into(), json!("fx_trial_vary"));
    if let Some(written) = timed {
        canonical.insert("hours".into(), written);
    }
    if let Some((_, own_hours)) = &together {
        // The first asset's hours may be its own: the query keeps what it wrote for all, and
        // for each.
        canonical.remove("asset");
        canonical.insert("assets".into(), json!(assets));
        canonical.remove("hours");
        if let Some(hours) = common_hours {
            canonical.insert("hours".into(), hours);
        }
        if let Some(own) = own_hours {
            canonical.insert("hours_by_asset".into(), Value::Object(own.clone()));
        }
    }
    match sample {
        Some(sample) => {
            canonical.insert(
                "vary".into(),
                Value::Array(ranges.iter().map(Range::canonical).collect()),
            );
            canonical.insert("sample".into(), sample.canonical());
        }
        None => {
            canonical.remove("sample");
            canonical.insert(
                "vary".into(),
                Value::Array(
                    names
                        .iter()
                        .zip(&values)
                        .map(|(name, of)| json!({"name": name, "values": of}))
                        .collect(),
                ),
            );
        }
    }
    // Written only when asked for, with what was left out filled in: the id of a query
    // without `refine` is what it was.
    if let Some(refine) = refine {
        canonical.insert(
            "refine".into(),
            json!({"by": said[refine.by], "stages": refine.stages, "around": refine.around,
                "min_trades": refine.min_trades}),
        );
    }
    // Written only when asked for: the id of a query without it is what it was.
    if days {
        canonical.insert("days".into(), json!(true));
    } else {
        canonical.remove("days");
    }
    // Kept only when asked for: a query without it is what it was.
    if daily {
        canonical.insert("daily".into(), json!(true));
    } else {
        canonical.remove("daily");
    }
    match roll {
        Some(roll) => canonical.insert("roll".into(), roll.canonical()),
        None => canonical.remove("roll"),
    };
    match chance {
        Some(chance) => canonical.insert("chance".into(), chance.canonical()),
        None => canonical.remove("chance"),
    };
    match effects {
        Some(effects) => canonical.insert("effects".into(), effects.canonical(said)),
        None => canonical.remove("effects"),
    };
    match narrow {
        Some(narrow) => canonical.insert("narrow".into(), narrow.canonical(said)),
        None => canonical.remove("narrow"),
    };
    // The stretch held is refused here when its trial is, not after the search. The query
    // keeps its own `to`: the runs' is where the stretch held begins.
    for (at, held) in held_bases.iter().enumerate() {
        let trial = FxTrialVary::trial(held, &names, &runs[0].0)?;
        if at == 0 {
            canonical.insert("to".into(), trial.canonical["to"].clone());
            // Its own `until` too (the runs' is where the stretch held begins).
            match trial.canonical.get("until") {
                Some(until) => canonical.insert("until".into(), until.clone()),
                None => canonical.remove("until"),
            };
        }
    }
    match &hold {
        Some(hold) => canonical.insert("hold".into(), hold.canonical()),
        None => canonical.remove("hold"),
    };
    let canonical = Value::Object(canonical);
    let first = FxTrialVary::trial(base, &names, &all_points[0])?;
    Ok(FxTrialVary {
        id: crate::query::hex(&Sha256::digest(canonical.to_string().as_bytes())),
        canonical,
        names,
        first,
        points: all_points,
        made: std::sync::Mutex::new(runs),
        sampled: sample.is_some(),
        refine,
        max_runs,
        days,
        daily,
        roll,
        chance,
        effects,
        narrow,
        hold,
        held_bases,
        before: None,
        auto: None,
        seed: sample.map_or(0, |sample| sample.seed),
        ranges,
        assets,
        bases,
        whole,
    })
}

/// A run's trading day: the run, the day (days since 1970-01-01), and the count, the summed
/// return and the summed pips of the trades closed on it, the same of those entered on it,
/// and what the trades closed on it paid (as a return and in pips).
type DayRow = (u32, i32, [f64; 8]);

/// What is kept of the runs' results: a row a run, and what every run says alike. A run's
/// result is read as it comes and not kept (it holds a table of days and more: 2,000 of them
/// at once would be hundreds of megabytes).
#[derive(Default)]
pub struct Rows {
    rows: Vec<Value>,
    /// `asset`, `pair`, `pip_size` and `frame` of the first run.
    alike: Map<String, Value>,
    /// The stage the next rows are of (0: the grid).
    stage: usize,
    /// The stages of `refine` begun: `{"stage", "around", "runs"}`.
    stages: Vec<Value>,
    /// The points a stage went around already.
    centres: Vec<Vec<u64>>,
    /// `run_days`: the run, the trading day, the trades closed on it with their returns and
    /// pips, and the trades entered on it with theirs.
    days: Vec<DayRow>,
    /// How many rows `run_days` would have: those over [`MAX_DAY_ROWS`] are not kept.
    day_rows: usize,
    /// The period's trading days that have a bar (days since 1970-01-01), from the first run.
    bar_days: Vec<i32>,
    /// With `roll` or `chance`: each run's trades by the trading day, summed from the first
    /// day on.
    summed: Vec<Summed>,
    /// With `roll` or `chance`: how many of runs × trading days there would be, when over
    /// [`MAX_ROLL_CELLS`] (nothing more is kept then).
    roll_over: Option<usize>,
    /// With `assets`: what the runs of the stage going say so far, the assets tried added
    /// up ([`Rows::add_on`]), until [`Rows::close`] makes their rows.
    together: Vec<Together>,
    /// With `assets`: the trading days that have a bar of any of the assets.
    days_together: std::collections::BTreeSet<i32>,
    /// With `assets`: how many days of `together` are held.
    held_days: usize,
    /// With `hold`: the runs tried on the stretch held, once the search is over.
    held: Option<Box<Held>>,
}

/// The runs tried on the stretch held.
#[derive(Default)]
struct Held {
    /// The row (of the search) each run is: the places first, then with `all` the points
    /// of the sample that are not a place.
    of: Vec<usize>,
    /// How many of `of` are the places.
    places: usize,
    /// Their rows on the stretch held, in the order of `of`.
    rows: Rows,
}

/// A run on the assets tried so far.
#[derive(Default)]
struct Together {
    /// The trades, the wins, the losses, the summed return, the gross profit, the gross loss
    /// and the bars held.
    sums: [f64; 7],
    /// The assets whose trades came to a gain, and those that traded.
    positive: u64,
    traded: u64,
    /// The days a trade was closed or entered on, in order, with their eight figures.
    days: Vec<(i32, [f64; 8])>,
}

/// A point as a key: the bits of its values (`-0.0` as `0.0`).
fn point(values: &[f64]) -> Vec<u64> {
    values.iter().map(|v| (v + 0.0).to_bits()).collect()
}

/// The middle of `values` (the mean of the two in the middle of an even number).
fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let half = values.len() / 2;
    if values.len() % 2 == 1 {
        values[half]
    } else {
        (values[half - 1] + values[half]) / 2.0
    }
}

impl Rows {
    /// Takes the row of the run that gave the names the values `chosen` from its `fx_trial`
    /// result.
    pub fn add(&mut self, vary: &FxTrialVary, chosen: &[Value], result: &Value) {
        if self.rows.is_empty() {
            for key in ["asset", "pair", "pip_size", "frame"] {
                self.alike.insert(key.into(), result[key].clone());
            }
        }
        if let Some(days) = result["bar_days"]
            .as_array()
            .filter(|_| self.rows.is_empty())
        {
            self.bar_days = days
                .iter()
                .map(|day| day.as_i64().unwrap_or_default() as i32)
                .collect();
            let cells = vary.points.len().saturating_mul(self.bar_days.len());
            self.roll_over = (vary.summed() && cells > MAX_ROLL_CELLS).then_some(cells);
        }
        if vary.summed() && self.roll_over.is_none() {
            let number = |value: &Value| value.as_f64().unwrap_or_default();
            self.summed.push(crate::fx_trial_roll::summed(
                &self.bar_days,
                result["days"].as_array().into_iter().flatten().map(|day| {
                    (
                        day[0].as_i64().unwrap_or_default() as i32,
                        [1, 2, 3, 4, 5, 6, 7, 8].map(|at| number(&day[at])),
                    )
                }),
            ));
        }
        for day in result["days"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|_| vary.days)
        {
            self.day_rows += 1;
            if self.day_rows <= MAX_DAY_ROWS {
                self.days.push((
                    self.rows.len() as u32,
                    day[0].as_i64().unwrap_or_default() as i32,
                    [1, 2, 3, 4, 5, 6, 7, 8].map(|at| day[at].as_f64().unwrap_or_default()),
                ));
            }
        }
        let all = &result["summary"]["all"];
        self.rows.push(Value::Array(
            vary.staged()
                .then(|| json!(self.stage))
                .into_iter()
                .chain(chosen.iter().cloned())
                .chain(SAID.iter().map(|key| all[*key].clone()))
                .chain(vary.daily.then(|| {
                    json!(day_ratio(
                        self.bar_days.len(),
                        result["days"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|day| day[2].as_f64().unwrap_or_default()),
                    ))
                }))
                .collect(),
        ));
    }

    /// Takes what the `at`-th run of the stage going says on one more of `assets`, from its
    /// `fx_trial` result. [`Rows::close`] makes the rows when every asset is taken.
    pub fn add_on(&mut self, vary: &FxTrialVary, at: usize, result: &Value) {
        if self.alike.is_empty() {
            self.alike.insert("assets".into(), json!(vary.assets));
            self.alike.insert("frame".into(), result["frame"].clone());
        }
        if let Some(days) = result["bar_days"].as_array() {
            self.days_together.extend(
                days.iter()
                    .map(|day| day.as_i64().unwrap_or_default() as i32),
            );
            let cells = vary.points.len().saturating_mul(self.days_together.len());
            if (vary.summed() || vary.daily) && cells > MAX_ROLL_CELLS {
                self.roll_over = Some(cells);
            }
        }
        if self.together.len() <= at {
            self.together.resize_with(at + 1, Together::default);
        }
        let all = &result["summary"]["all"];
        let said = |key: &str| all[key].as_f64().unwrap_or_default();
        let run = &mut self.together[at];
        let trades = said("trades");
        for (sum, more) in run.sums.iter_mut().zip([
            trades,
            said("wins"),
            said("losses"),
            said("sum_return"),
            said("gross_profit"),
            said("gross_loss"),
            said("mean_bars") * trades,
        ]) {
            *sum += more;
        }
        run.traded += u64::from(trades > 0.0);
        run.positive += u64::from(said("sum_return") > 0.0);
        // The days are kept while a table of them can still be answered with.
        let keep = if vary.summed() || vary.daily {
            self.roll_over.is_none()
        } else {
            vary.days && self.held_days <= MAX_DAY_ROWS
        };
        if !keep {
            return;
        }
        let more = result["days"].as_array().into_iter().flatten().map(|day| {
            (
                day[0].as_i64().unwrap_or_default() as i32,
                [1, 2, 3, 4, 5, 6, 7, 8].map(|at| day[at].as_f64().unwrap_or_default()),
            )
        });
        // Both in the order of the days: a day of both is the sum.
        let before = std::mem::take(&mut run.days);
        self.held_days -= before.len();
        let mut before = before.into_iter().peekable();
        for (day, of) in more {
            while let Some(earlier) = before.next_if(|(other, _)| *other < day) {
                run.days.push(earlier);
            }
            match before.next_if(|(other, _)| *other == day) {
                Some((_, mut same)) => {
                    for (sum, add) in same.iter_mut().zip(of) {
                        *sum += add;
                    }
                    run.days.push((day, same));
                }
                None => run.days.push((day, of)),
            }
        }
        run.days.extend(before);
        self.held_days += run.days.len();
    }

    /// Makes the rows of `runs`, the stage going, from what [`Rows::add_on`] took of them on
    /// every asset.
    pub fn close(&mut self, vary: &FxTrialVary, runs: &[Vec<Value>]) {
        if self.rows.is_empty() {
            self.bar_days = self.days_together.iter().copied().collect();
        }
        let mut together = std::mem::take(&mut self.together);
        together.resize_with(runs.len(), Together::default);
        self.held_days = 0;
        for (chosen, run) in runs.iter().zip(together) {
            if vary.summed() && self.roll_over.is_none() {
                self.summed.push(crate::fx_trial_roll::summed(
                    &self.bar_days,
                    run.days.iter().copied(),
                ));
            }
            for (day, of) in run.days.iter().filter(|_| vary.days) {
                self.day_rows += 1;
                if self.day_rows <= MAX_DAY_ROWS {
                    self.days.push((self.rows.len() as u32, *day, *of));
                }
            }
            let [trades, wins, losses, sum, profit, loss, bars] = run.sums;
            let each = |figure: f64| (trades > 0.0).then(|| figure / trades);
            self.rows.push(Value::Array(
                vary.staged()
                    .then(|| json!(self.stage))
                    .into_iter()
                    .chain(chosen.iter().cloned())
                    .chain([
                        json!(trades as u64),
                        json!(wins as u64),
                        json!(losses as u64),
                        json!(each(wins)),
                        json!(sum),
                        json!(each(sum)),
                        json!(profit),
                        json!(loss),
                        json!((loss > 0.0).then(|| profit / loss)),
                        json!(each(bars)),
                        json!(run.positive),
                        json!(run.traded),
                    ])
                    .chain(vary.daily.then(|| {
                        json!(day_ratio(
                            self.bar_days.len(),
                            run.days.iter().map(|(_, of)| of[1]),
                        ))
                    }))
                    .collect(),
            ));
        }
    }

    /// The names of a row's values: `stage` with `refine`, the names varied, then what a
    /// run says.
    pub fn columns(vary: &FxTrialVary) -> Vec<&str> {
        vary.staged()
            .then_some("stage")
            .into_iter()
            .chain(vary.names.iter().map(String::as_str))
            .chain(vary.said().iter().copied())
            .collect()
    }

    /// `asset`, `pair`, `pip_size` and `frame` of the first run (what every run's result says
    /// alike), once a run is in.
    pub fn alike(&self) -> &Map<String, Value> {
        &self.alike
    }

    /// How many runs have given their row.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The rows from the `from`-th on.
    pub fn since(&self, from: usize) -> &[Value] {
        &self.rows[from..]
    }

    /// The stages of `refine` begun so far: `{"stage", "around", "runs"}` each.
    pub fn stages(&self) -> &[Value] {
        &self.stages
    }

    /// Begins the next stage of `refine`: its runs, none when there is nothing more to try
    /// (no point with enough trades is left, or every value between is tried).
    ///
    /// A point is chosen by the lesser of its own `by` and the median of `by` over itself and
    /// the points beside it (the next value tried of one name, the others the same): a level
    /// place before a lone peak, and never a pit between peaks. Of equal ones the greater
    /// own `by`, then the earlier row. The stage tries, around each chosen point, the values halfway to the next
    /// values tried of each name, in every combination not tried yet.
    pub fn refine(&mut self, vary: &FxTrialVary) -> Result<Vec<Vec<Value>>, QqlError> {
        if let Some(narrow) = vary.narrow {
            return self.narrow(vary, &narrow);
        }
        let Some(refine) = vary.refine else {
            return Ok(Vec::new());
        };
        let names = vary.names.len();
        let values = |row: &Value| -> Vec<f64> {
            (0..names)
                .map(|axis| row[1 + axis].as_f64().unwrap_or(f64::NAN))
                .collect()
        };
        let by = |row: &Value| row[1 + names + refine.by].as_f64();
        let mut tried: std::collections::HashMap<Vec<u64>, usize> =
            std::collections::HashMap::with_capacity(self.rows.len());
        let mut axes: Vec<Vec<f64>> = vec![Vec::new(); names];
        for (at, row) in self.rows.iter().enumerate() {
            let of = values(row);
            for (axis, value) in of.iter().enumerate() {
                axes[axis].push(*value);
            }
            tried.insert(point(&of), at);
        }
        for axis in &mut axes {
            axis.sort_by(f64::total_cmp);
            axis.dedup();
        }
        // The values tried just below and above `value` of a name.
        let beside = |axis: usize, value: f64| -> [Option<f64>; 2] {
            let at = axes[axis].partition_point(|v| *v < value);
            [
                at.checked_sub(1).map(|below| axes[axis][below]),
                axes[axis].get(at + 1).copied(),
            ]
        };
        let mut scored: Vec<(f64, f64, f64, usize)> = Vec::new();
        for (at, row) in self.rows.iter().enumerate() {
            let of = values(row);
            let enough = row[1 + names].as_u64().unwrap_or(0) >= refine.min_trades;
            let Some(own) = by(row).filter(|_| enough && !self.centres.contains(&point(&of)))
            else {
                continue;
            };
            let mut near = vec![own];
            for axis in 0..names {
                for other in beside(axis, of[axis]).into_iter().flatten() {
                    let mut moved = of.clone();
                    moved[axis] = other;
                    if let Some(said) = tried.get(&point(&moved)).and_then(|i| by(&self.rows[*i])) {
                        near.push(said);
                    }
                }
            }
            // Points alike in the count of pairs that gained: the greater summed return.
            let tie = if vary.said()[refine.by] == "positive_pairs" {
                row[1 + names + 4].as_f64().unwrap_or(f64::MIN)
            } else {
                0.0
            };
            scored.push((median(&mut near).min(own), own, tie, at));
        }
        scored.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then(b.1.total_cmp(&a.1))
                .then(b.2.total_cmp(&a.2))
                .then(a.3.cmp(&b.3))
        });
        scored.truncate(refine.around);
        let mut around: Vec<Value> = Vec::new();
        let mut queued: std::collections::HashSet<Vec<u64>> = std::collections::HashSet::new();
        let mut runs: Vec<Vec<Value>> = Vec::new();
        for (_, _, _, at) in scored {
            let centre = values(&self.rows[at]);
            self.centres.push(point(&centre));
            around.push(Value::Array(
                self.rows[at]
                    .as_array()
                    .map_or_else(Vec::new, |row| row[1..1 + names].to_vec()),
            ));
            // Of each name: the value, and those halfway to the values tried beside it.
            let about: Vec<Vec<f64>> = (0..names)
                .map(|axis| {
                    let value = centre[axis];
                    let [below, above] = beside(axis, value);
                    let mut of = vec![value];
                    for other in [below, above].into_iter().flatten() {
                        let mut between = (value + other) / 2.0;
                        if vary.whole[axis] {
                            between = between.round();
                        }
                        if between != value && between != other && between.is_finite() {
                            of.push(between);
                        }
                    }
                    of.sort_by(f64::total_cmp);
                    of.dedup();
                    of
                })
                .collect();
            let total: usize = about.iter().map(Vec::len).product();
            for run in 0..total {
                // The later name turns faster.
                let mut rest = run;
                let mut of = vec![0.0; names];
                for axis in (0..names).rev() {
                    of[axis] = about[axis][rest % about[axis].len()];
                    rest /= about[axis].len();
                }
                let key = point(&of);
                if tried.contains_key(&key) || !queued.insert(key) {
                    continue;
                }
                let chosen: Vec<Value> = of
                    .iter()
                    .enumerate()
                    .map(|(axis, value)| {
                        if vary.whole[axis] {
                            json!(*value as i64)
                        } else {
                            json!(value)
                        }
                    })
                    .collect();
                runs.push(chosen);
            }
        }
        if runs.is_empty() {
            return Ok(runs);
        }
        self.stage += 1;
        self.stages
            .push(json!({"stage": self.stage, "around": around, "runs": runs.len()}));
        Ok(runs)
    }

    /// The runs so far in shares of the names' ranges, for `narrow`.
    fn in_shares(&self, vary: &FxTrialVary, by: usize) -> Vec<crate::fx_trial_narrow::Point> {
        let names = vary.names.len();
        self.rows
            .iter()
            .map(|row| crate::fx_trial_narrow::Point {
                at: (0..names)
                    .map(|axis| vary.ranges[axis].share(row[1 + axis].as_f64().unwrap_or(f64::NAN)))
                    .collect(),
                trades: row[1 + names].as_u64().unwrap_or(0),
                by: row[1 + names + by].as_f64(),
            })
            .collect()
    }

    /// Begins the next stage of `narrow`: more points around the places that did best so
    /// far, each in a box half as wide as the stage before's. None when no run is a place
    /// (too few trades everywhere) or every point around them is tried.
    fn narrow(&mut self, vary: &FxTrialVary, narrow: &Narrow) -> Result<Vec<Vec<Value>>, QqlError> {
        use crate::fx_trial_narrow::{around, edges, half_width, places};
        let names = vary.names.len();
        let stage = self.stage + 1;
        let half = half_width(stage);
        let points = self.in_shares(vary, narrow.by());
        let chosen = places(narrow, &points, half);
        let mut tried: std::collections::HashSet<Vec<u64>> = self
            .rows
            .iter()
            .map(|row| {
                point(
                    &(0..names)
                        .map(|axis| row[1 + axis].as_f64().unwrap_or(f64::NAN))
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        // The rest of the stage's runs go around the places (none when all are new points).
        let each = match (narrow.runs - narrow.fresh) / chosen.len().max(1) {
            0 if narrow.fresh < narrow.runs => 1,
            each => each,
        };
        // With more places than runs left for them, the first places get one each: a stage
        // adds no more than `narrow.runs` (what `max_runs` and the answer's most count on).
        let most = narrow.runs - narrow.fresh;
        let mut runs: Vec<Vec<Value>> = Vec::new();
        let (mut centres, mut at_edge) = (Vec::new(), Vec::new());
        for (nth, place) in chosen.iter().enumerate() {
            if runs.len() >= most {
                break;
            }
            let centre = &points[place.run].at;
            let values = &self.rows[place.run].as_array().expect("a row")[1..1 + names];
            centres.push(Value::Array(values.to_vec()));
            for (axis, upper) in edges(centre, half) {
                at_edge.push(json!([
                    vary.names[axis],
                    if upper { "to" } else { "from" },
                    values[axis]
                ]));
            }
            // Turned by the stage and the place: no two boxes get the same points.
            let seed = vary
                .seed
                .wrapping_add((stage as u64) << 32)
                .wrapping_add((nth as u64 + 1) << 16);
            for shares in around(centre, half, each, seed) {
                let chosen: Vec<Value> = shares
                    .iter()
                    .zip(&vary.ranges)
                    .map(|(share, range)| range.at(*share))
                    .collect();
                let key = point(
                    &chosen
                        .iter()
                        .map(|v| v.as_f64().unwrap_or(f64::NAN))
                        .collect::<Vec<_>>(),
                );
                if runs.len() >= most || !tried.insert(key) {
                    continue;
                }
                runs.push(chosen);
            }
        }
        // `fresh`: the sample's own sequence, from where the stages before left it (the
        // same points whatever the places were).
        let around = runs.len();
        if narrow.fresh > 0 {
            use crate::fx_trial_narrow::{place, turn};
            let sampled = vary.canonical["sample"]["runs"].as_u64().unwrap_or(0);
            let from = sampled + ((stage - 1) * narrow.fresh) as u64;
            for at in from + 1..=from + narrow.fresh as u64 {
                let chosen: Vec<Value> = vary
                    .ranges
                    .iter()
                    .enumerate()
                    .map(|(axis, range)| {
                        range.at((place(at, PRIMES[axis]) + turn(vary.seed, axis)).fract())
                    })
                    .collect();
                let key = point(
                    &chosen
                        .iter()
                        .map(|v| v.as_f64().unwrap_or(f64::NAN))
                        .collect::<Vec<_>>(),
                );
                if !tried.insert(key) {
                    continue;
                }
                runs.push(chosen);
            }
        }
        if runs.is_empty() {
            return Ok(runs);
        }
        self.stage = stage;
        let mut said = json!({"stage": stage, "around": centres, "runs": runs.len(),
            "half_width": half, "edges": at_edge});
        if narrow.fresh > 0 {
            said["fresh"] = json!(runs.len() - around);
        }
        self.stages.push(said);
        Ok(runs)
    }

    /// The places of every run, read as a stage reads them.
    fn places(&self, vary: &FxTrialVary, narrow: &Narrow) -> Vec<crate::fx_trial_narrow::Place> {
        use crate::fx_trial_narrow::{half_width, places};
        // Apart by the first stage's box: places, not points of one place.
        places(narrow, &self.in_shares(vary, narrow.by()), half_width(1))
    }

    /// With `hold`, when the search is over: the runs of the stretch held, the places found
    /// and with `all` every point of the sample. Asked once; none without `hold` or a place.
    pub fn hold(&mut self, vary: &FxTrialVary) -> Result<Vec<Vec<Value>>, QqlError> {
        let (Some(hold), Some(narrow)) = (&vary.hold, vary.narrow) else {
            return Ok(Vec::new());
        };
        let mut of: Vec<usize> = self
            .places(vary, &narrow)
            .iter()
            .map(|place| place.run)
            .collect();
        let places = of.len();
        if hold.all {
            let sample: Vec<usize> = (0..self.rows.len())
                .filter(|row| self.rows[*row][0] == 0 && !of.contains(row))
                .collect();
            of.extend(sample);
        }
        let names = vary.names.len();
        let runs = of
            .iter()
            .map(|row| self.rows[*row].as_array().expect("a row")[1..1 + names].to_vec())
            .collect::<Vec<Vec<Value>>>();
        self.held = Some(Box::new(Held {
            of,
            places,
            rows: Rows::default(),
        }));
        Ok(runs)
    }

    /// [`Rows::add`] for a run of the stretch held.
    pub fn add_held(&mut self, vary: &FxTrialVary, chosen: &[Value], result: &Value) {
        if let Some(held) = &mut self.held {
            held.rows.add(vary, chosen, result);
        }
    }

    /// [`Rows::add_on`] for a run of the stretch held.
    pub fn add_held_on(&mut self, vary: &FxTrialVary, at: usize, result: &Value) {
        if let Some(held) = &mut self.held {
            held.rows.add_on(vary, at, result);
        }
    }

    /// [`Rows::close`] for the runs of the stretch held.
    pub fn close_held(&mut self, vary: &FxTrialVary, runs: &[Vec<Value>]) {
        if let Some(held) = &mut self.held {
            held.rows.close(vary, runs);
        }
    }

    /// How many runs of the stretch held have given their row.
    pub fn held_len(&self) -> usize {
        self.held.as_ref().map_or(0, |held| held.rows.len())
    }

    /// `hold` of the answer.
    fn held(&self, vary: &FxTrialVary, hold: &Hold, narrow: &Narrow) -> Value {
        let said = vary.said();
        let first = 1 + vary.names.len();
        let empty = Held::default();
        let held = self.held.as_deref().unwrap_or(&empty);
        let figures = |row: &Value| row.as_array().expect("a row")[first..].to_vec();
        let mut out = hold.canonical();
        out["search_to"] = json!(hold.from);
        let columns: Vec<&str> = ["run", "period"]
            .into_iter()
            .chain(said.iter().copied())
            .collect();
        out["places"] = json!({
            "columns": columns,
            "rows": held.of[..held.places.min(held.rows.len())]
                .iter()
                .zip(&held.rows.rows)
                .flat_map(|(row, there)| {
                    [("search", &self.rows[*row]), ("hold", there)].map(|(period, of)| {
                        Value::Array(
                            [json!(row), json!(period)]
                                .into_iter()
                                .chain(figures(of))
                                .collect(),
                        )
                    })
                })
                .collect::<Vec<_>>(),
        });
        if hold.all && held.rows.len() == held.of.len() {
            // The points of the sample, those with enough trades in the search: the same
            // runs on both sides.
            let trades = |row: &Value| row[first].as_u64().unwrap_or(0);
            let by = |row: &Value| row[first + narrow.by()].as_f64();
            let sample: Vec<(&Value, &Value)> = held
                .of
                .iter()
                .zip(&held.rows.rows)
                .filter(|(row, _)| self.rows[**row][0] == 0)
                .map(|(row, there)| (&self.rows[*row], there))
                .collect();
            let counted: Vec<(f64, Option<f64>)> = sample
                .iter()
                .filter(|(here, _)| trades(here) >= narrow.min_trades())
                .filter_map(|(here, there)| Some((by(here)?, by(there))))
                .collect();
            let line = |period: &str, mut values: Vec<f64>| {
                let positive = values.iter().filter(|v| **v > 0.0).count();
                json!([
                    period,
                    values.len(),
                    (!values.is_empty()).then(|| positive as f64 / values.len() as f64),
                    (!values.is_empty()).then(|| median(&mut values)),
                ])
            };
            let both: Vec<(f64, f64)> = counted
                .iter()
                .filter_map(|(here, there)| Some((*here, (*there)?)))
                .collect();
            out["sample"] = json!({
                "by": said[narrow.by()],
                "min_trades": narrow.min_trades(),
                "runs": sample.len(),
                "left_out": sample.len() - counted.len(),
                "columns": ["period", "runs", "positive_share", "median"],
                "rows": [
                    line("search", counted.iter().map(|(here, _)| *here).collect()),
                    line("hold", both.iter().map(|(_, there)| *there).collect()),
                ],
                "rank_corr": crate::fx_trial_roll::rank_correlation(&both),
            });
        }
        out
    }

    /// The answer of the query: refused when `run_days` would have more rows than
    /// [`MAX_DAY_ROWS`].
    pub fn answer(mut self, vary: &FxTrialVary) -> Result<Value, QqlError> {
        if let Some(cells) = self.roll_over {
            return Err(QqlError::new(
                "QQL_TOO_LARGE",
                format!(
                    "roll・chance・daily の表（通り × 期間の取引日）が{cells}で、上限の{MAX_ROLL_CELLS}を超えます。通りを減らすか、期間を短くします"
                ),
            ));
        }
        if self.day_rows > MAX_DAY_ROWS {
            return Err(QqlError::new(
                "QQL_TOO_LARGE",
                format!(
                    "days の行（通り × 取引のあった取引日）が{}行で、上限の{MAX_DAY_ROWS}行を超えます。通りを減らすか、期間を短くします",
                    self.day_rows
                ),
            ));
        }
        let columns = Rows::columns(vary);
        let mut out = Map::new();
        out.insert("kind".into(), json!("fx_trial_vary"));
        out.extend(std::mem::take(&mut self.alike));
        out.insert("total_runs".into(), json!(self.rows.len()));
        let runs = self.rows.len();
        // Read before the rows are given away.
        let held = match (&vary.hold, vary.narrow) {
            (Some(hold), Some(narrow)) => Some(self.held(vary, hold, &narrow)),
            _ => None,
        };
        let narrowed = vary.narrow.map(|narrow| {
            let said = vary.said();
            let found = self.places(vary, &narrow);
            let edges: Vec<Value> = self
                .stages
                .iter()
                .flat_map(|stage| {
                    stage["edges"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|edge| json!([stage["stage"], edge[0], edge[1], edge[2]]))
                })
                .collect();
            let mut out = narrow.canonical(said);
            out["done"] = json!(self.stages);
            out["edges"] = json!({"columns": ["stage", "name", "side", "value"], "rows": edges});
            out["places"] = json!({
                "columns": ["run", "stage", said[narrow.by()], "near_median"],
                "rows": found
                    .iter()
                    .map(|p| json!([p.run, self.rows[p.run][0], p.own, p.near]))
                    .collect::<Vec<_>>(),
            });
            // What the places were chosen among, in numbers: with none (or none above zero),
            // these say why. Null where no run is read.
            let points = self.in_shares(vary, narrow.by());
            let mut figures: Vec<f64> = points
                .iter()
                .filter(|p| p.trades >= narrow.min_trades())
                .filter_map(|p| p.by.filter(|by| by.is_finite()))
                .collect();
            figures.sort_by(f64::total_cmp);
            let middle = match figures.len() {
                0 => None,
                n if n % 2 == 1 => Some(figures[n / 2]),
                n => Some((figures[n / 2 - 1] + figures[n / 2]) / 2.0),
            };
            out["read"] = json!({
                "runs": points.len(),
                "min_trades": narrow.min_trades(),
                "with_min_trades": points.iter().filter(|p| p.trades >= narrow.min_trades()).count(),
                "most_trades": points.iter().map(|p| p.trades).max(),
                "counted": figures.len(),
                "positive": figures.iter().filter(|by| **by > 0.0).count(),
                "median": middle,
                "best": figures.last(),
            });
            // A place is one run of those that did as well: how far they reach, by name.
            let names = vary.names.len();
            let alike =
                crate::fx_trial_narrow::alike(&narrow, &self.in_shares(vary, narrow.by()), &found);
            let columns: Vec<Value> = ["run", "runs"]
                .into_iter()
                .map(Value::from)
                .chain(vary.names.iter().map(|name| json!(name)))
                .collect();
            out["alike"] = json!({
                "columns": columns,
                "rows": found
                    .iter()
                    .zip(&alike)
                    .map(|(place, runs)| {
                        let reach = (0..names).map(|axis| {
                            let values = || {
                                runs.iter()
                                    .filter_map(|run| self.rows[*run][1 + axis].as_f64())
                            };
                            json!([
                                values().fold(f64::INFINITY, f64::min),
                                values().fold(f64::NEG_INFINITY, f64::max),
                            ])
                        });
                        Value::Array(
                            [json!(place.run), json!(runs.len())]
                                .into_iter()
                                .chain(reach)
                                .collect(),
                        )
                    })
                    .collect::<Vec<_>>(),
            });
            out
        });
        let effects = vary.effects.map(|spec| {
            let said = vary.said();
            // With `narrow`: the points of the sample only (stage 0). Those added around the
            // good places are not spread over the ranges.
            let first = usize::from(vary.staged());
            let points: Vec<crate::fx_trial_effects::Point> = self
                .rows
                .iter()
                .filter(|row| first == 0 || row[0] == 0)
                .map(|row| crate::fx_trial_effects::Point {
                    values: (0..vary.names.len())
                        .map(|k| row[first + k].as_f64().unwrap_or(f64::NAN))
                        .collect(),
                    trades: row[first + vary.names.len()].as_u64().unwrap_or(0),
                    by: row[first + vary.names.len() + spec.by()].as_f64(),
                })
                .collect();
            // The runs are split into parts from the query's id: the same answer every time.
            let seed = u64::from_str_radix(vary.id.get(..16).unwrap_or("0"), 16).unwrap_or(0);
            crate::fx_trial_effects::effects(&spec, said, &vary.names, seed, &points)
        });
        out.insert(
            "runs".into(),
            json!({"columns": columns, "rows": self.rows}),
        );
        let mut notes = vec![
            "規則と約定は fx_trial と同じで、vary の名前の値だけを置き換えて1通りずつ試算します"
                .to_owned(),
            format!(
                "{runs}通りを試しています。成績の良い値だけを選ぶと、試した数のぶん良く見えます。選んだ値は、選ぶのに使っていない期間の fx_trial で確かめます"
            ),
            "数字だけで、良し悪しのラベルも閾値も付けません。取引の一覧・日ごとの足は、値を決めた fx_trial で見ます"
                .to_owned(),
        ];
        if vary.sampled {
            notes.push(
                "sample の通りは格子ではなく、名前ごとの範囲の全体にむらなく散らした点です（どの通りも全部の名前の値が違います）。1つの名前の効きは、その名前の値で通りを区切って比べて読みます。同じ seed なら同じ点、seed を替えると別の点です。点と点の間にある細い山は見えません"
                    .to_owned(),
            );
        }
        if vary.daily {
            notes.push(
                "day_ratio は、取引日ごとの損益（その日に決済した取引の割合の損益の合計。取引のない日は 0、費用込み）の平均 ÷ 標準偏差です。期間の取引日（足のある日）の全部で数えます。取引の回数と1回の大きさの両方が入るので、mean_return（取引の少ない所に寄る）と sum_return（取引の多い所に寄る）の間の物差しになります。取引日の数の平方根を掛けると、平均が 0 かを見る t の値に当たります（日ごとの損益が互いに独立なら。持ち越しや連敗があると大きめに出ます）。年率にはしていません。取引日が2日に満たないか、どの日も同じ値のときは null です"
                    .to_owned(),
            );
        }
        if !vary.assets.is_empty() {
            notes.push(format!(
                "assets の{}ペアそれぞれで同じ通りを試算し、行はペアを合わせた数字です（件数と合計から正確に出せるものだけ。1pips の大きさがペアで違うので pips の列はなく、割合で数えます。profit_factor は割合の利益の合計 ÷ 損失の合計）。positive_pairs は sum_return がプラスだったペアの数、pairs_traded は取引が1回でもあったペアの数です。ペアごとの数字は、値を決めた fx_trial_pairs で見ます",
                vary.assets.len()
            ));
            notes.push(
                "ペアを合わせた数字は、1ペア1単位（同じ数量）の足し算です。値動きの大きいペア・取引の多いペアが重くなります。run_days・roll の pips の数字は、大きさの違う pips をそのまま足したものなので、割合の数字（sum_return・mean_return）で読みます。日ごとの表は、どれかのペアに足のある取引日で数えます"
                    .to_owned(),
            );
        }
        if let Some(refine) = vary.refine {
            out.insert(
                "refine".into(),
                json!({"by": vary.said()[refine.by], "stages": refine.stages, "around": refine.around,
                    "min_trades": refine.min_trades, "done": self.stages}),
            );
            notes.push(format!(
                "stage 1 からの通りは、前の段までの結果で {} の大きかった所（その点の値と、隣の点を合わせた中央値の小さいほうで比べる。取引が{}回以上の点）の周りを選んで足したものです。結果を見て選んだ通りなので、試した数（{runs}通り）に入れて読みます",
                vary.said()[refine.by],
                refine.min_trades
            ));
        }
        if vary.days {
            let rows: Vec<Value> = self
                .days
                .iter()
                .map(|(run, day, of)| {
                    json!([
                        run,
                        crate::fx::day_text(*day),
                        of[0] as u64,
                        of[1],
                        of[2],
                        of[3] as u64,
                        of[4],
                        of[5],
                        of[6],
                        of[7]
                    ])
                })
                .collect();
            out.insert(
                "run_days".into(),
                json!({"columns": ["run", "day", "trades", "sum_return", "sum_pips", "entered",
                    "entered_sum_return", "entered_sum_pips", "cost_return", "cost_pips"],
                    "rows": rows}),
            );
            notes.push(
                "run_days は、通り（run は runs の行の番号、0から）と取引日（day_start で区切る。fx_trial の trade_days と同じ）ごとに、その日に決済した取引の回数と損益（trades・sum_return・sum_pips）と、その日に建てた取引の回数と最終の損益（entered…）、その日に決済した取引が払った費用（cost_return・cost_pips。建てた足と決済した足の始値のスプレッドの半分ずつと、slippage_bps が約定をずらした分、commission_rate を書いていれば手数料。損益にはすでに入っています。スワップは入りません）です。どちらもない日の行はありません。前の区間で選んだ値を次の区間に当てる計算では、選ぶ側は決済した日、当てる側は建てた日で数えます"
                    .to_owned(),
            );
        }
        if let Some(roll) = &vary.roll {
            let days: Vec<String> = self
                .bar_days
                .iter()
                .map(|day| crate::fx::day_text(*day))
                .collect();
            let chosen: Vec<Vec<Value>> = vary.points.clone();
            out.insert(
                "roll".into(),
                crate::fx_trial_roll::roll(roll, &vary.names, &chosen, &days, &self.summed)?,
            );
            notes.extend([
                "roll は、期間の取引日（足のある日）を区間に分け、各区間の前の日（learn）に決済した取引だけで通りを選び、その通りが区間（apply）の中で建てた取引の最終の損益を数えます。選び方は、その点の by と、隣の点を合わせた中央値の小さいほう（取引が min_trades 回以上の点）です。選べる通りがない区間は、前に選んだ通りを続けます（how が kept。まだ無ければ建てません）".to_owned(),
                "roll.total の chained は選んだ通りをつないだ成績、fixed は最初に選んだ通りを替えずに続けた成績、runs_median・runs_mean は通りを1つ決めて全区間を通した成績の中央と平均、best_run はその最大（後から見て1通りで取れた上限）、best_steps は区間ごとの最大の合計（取れない上限）です。chained が runs_median と変わらなければ、選んだ効果はありません。over_median は、区間ごとの「選んだ通り − 全通りの中央」のばらつきです".to_owned(),
                "roll は1回流した結果からの足し算で、値を替えた時に前の通りの建玉が残る場合は両方を別々に数え、替えた時点で新しい通りが建玉を持っていた間の入りは数えません（日をまたいで持たない規則では起きません）。learn・apply・start・by・min_trades を替えて流し直した回数は、試した数に入れて読みます".to_owned(),
            ]);
        }
        if let Some(chance) = &vary.chance {
            // The draws are made from the query's id: the same answer every time.
            let seed = u64::from_str_radix(vary.id.get(..16).unwrap_or("0"), 16).unwrap_or(0);
            out.insert(
                "chance".into(),
                crate::fx_trial_chance::chance(chance, seed, &self.summed),
            );
            notes.push(format!(
                "chance は、どの通りにも優位性がないとしたら by がどこまで出るかです。期間の取引日を、続いた{}日のかたまりで重複ありで{}回引き直し（全部の通りで同じ日を引くので、似た通りは似たまま）、引き直した合計から元の合計を引いた値を通りごとに作ります。centre が costs（既定）なら、そこからその通りの取引が払った費用（建てた足と決済した足の始値のスプレッドの半分ずつと、slippage_bps が約定をずらした分、commission_rate を書いていれば手数料。スワップは入れない）を引きます: 優位性がなければ、払った費用の分だけ負けるとみなします。zero なら引きません（費用で全部の通りがマイナスの結果では、偶然の側がほとんど実際を上回ります）。levels は、実際の上位1%・5%・10%の値（level）以上だった通りの数（runs）と、偶然だけでその値以上になる通りの数の中央値・95%点です。max は通りの中の最大です。入らないもの: この問い合わせより前に試した数、かたまりより長い損益のつながり、スワップ。取引の少ない通りは引き直しで値が跳ねるので、偶然の側は大きめに出ます",
                chance.canonical()["block"],
                chance.canonical()["draws"]
            ));
        }
        if let Some(narrowed) = narrowed {
            notes.push(format!(
                "narrow: stage 1 からの通りは、それまでの通りで {by} の良かった所（その点の値と、近くの点〔名前の数の2倍〕を合わせた中央値の小さいほうで比べる。取引が min_trades 回以上の点。互いに離れた around 個。離れ方は、数字を動かす名前ほど重く測り、通りを分けると向きがそろわない名前は数えないので、効かない名前だけが違う通りは同じ所です）の周りの箱に、むらなく足した点です。箱の半分の幅は範囲の 15%、段ごとに半分（done の half_width）。箱が範囲の端で切れた所は edges に出ます: その名前は範囲の外に良い所があるかもしれません。read は、所を選ぶ元になった通りの数字です（runs は全部の通り、with_min_trades は取引が min_trades 回以上の通り、most_trades は通りの中でいちばん多い取引の数、counted は数字のある通り、positive はそのうち {by} が 0 より大きい通り、median と best はその中央と最大）。所が無い、または 0 より上の所が無い時は、ここが理由です: with_min_trades が 0 なら取引が足りず、positive が 0 なら全部の通りが 0 以下です。偶然でどこまで出るかは、同じ sample と seed に chance を書いた問い合わせ（narrow なし）で読みます。places は、全部の通りを同じ物差しで読んだ今の良い所です（run は runs の行の番号。互いに最初の段の箱の半分以上離れた所）。alike は、所ごとに「その所の点数（その点の値と近くの中央値の小さいほう）以上だった通り」のうち、その所がいちばん近いものの数と、名前ごとの値の範囲（[小さい端, 大きい端]）です。範囲が広ければ、良い所は1点でなく、その範囲に広がる台地や尾根です（範囲の中の全部が良いという意味ではありません）。by を替えると良い所は変わります: 1回あたりの数字（mean_return）は取引の少ない所に、合計（sum_return）は取引の多い所に寄ります。by と min_trades を替えて、所が動くかを見ます。結果を見て選んだ通りなので、試した数（{runs}通り）に入れて読みます。総当たりではないので、点と点の間の細い山は見えません",
                by = narrowed["by"].as_str().unwrap_or_default()
            ));
            if vary
                .narrow
                .is_some_and(|narrow| narrow.fresh > 0 || narrow.stages > 4)
            {
                notes.push(
                    "narrow の段: 箱の半分の幅は4段目（範囲の 1.875%）から先は同じです（それより狭くしません）。fresh を書いた段は、その数だけ、箱の周りではなく範囲の全体に散らした新しい点です（sample と同じ並びの続きなので、良かった所がどこでも同じ点。done の fresh はその段で足した数）。段を重ねると、点が増える分だけ、良い所の見落としが減り、広がりの読みが確かになります。いちばん良い1点の数字は、試した数が増えるほど偶然でも良く見えます".to_owned(),
                );
            }
            out.insert("narrow".into(), narrowed);
        }
        if let Some(effects) = effects {
            notes.push(format!(
                "effects は、散らした点を名前の値で区切って（bins。同じ値は分けません）、区切りごとの {} の中央値を並べたものです。取引が min_trades 回未満の通りと値のない通りは数えません（left_out）。all は数えた通り全体（プラスの割合・中央値）で、範囲（ranges）の中にむらなく置いた点の分布です。範囲を替えれば変わります。names の width は区切りの中央値の最大 − 最小、agree は、通りを parts 個の組に分け、組ごとに「その組を外した残りで選んだ、いちばん良い区切りといちばん悪い区切り」を、外した組の中で比べて、良いほうが上回った組の数です（parts_read は読めた組の数。選ぶ通りと確かめる通りは別です）。pairs は2つの名前をそれぞれ3つに区切ったマス（cells）の中央値で、beyond_each は「マス − その行の中央値 − その列の中央値 + 全体の中央値」の最大 − 最小です: 1つずつでは見えず、組で効く分です。least_runs はマスの通り数の最少で、小さいと pairs の agree は読めません。数字だけで、効く・効かないは決めていません",
                effects["by"].as_str().unwrap_or_default()
            ));
            out.insert("effects".into(), effects);
        }
        if let Some(held) = held {
            notes.push(format!(
                "hold: 通りは期間の from から {from} の手前までで試算し（runs・narrow・effects の数字はすべてこの期間）、narrow の places の通りだけを {from} から to までで1回試算しています。hold.places は、その通りごとに探した期間（search）と確かめた期間（hold）の数字を並べたものです。all を書くと sample の点も全部確かめた期間で試算し、hold.sample に、探した期間で取引が min_trades 回以上だった点の {by} のプラスの割合と中央値を期間ごとに並べ、rank_corr に2つの期間の順位相関を出します（系統の向きが残るかを読む数字）。確かめた期間を見て値や範囲を選び直すと、その期間はもう確かめになりません（以前に見た回数は hold.looks_before）。確かめた期間の初めは、指標の計算に要る足がそろうまで判断しません（その期間だけの fx_trial と同じ）",
                from = held["from"].as_str().unwrap_or_default(),
                by = vary.said()[vary.narrow.map_or(0, |narrow| narrow.by())],
            ));
            out.insert("hold".into(), held);
        }
        // The days of the period no earlier query of the same shape saw (null: none left).
        let unseen = json!(
            vary.before
                .as_ref()
                .zip(tried(&vary.canonical))
                .and_then(|(before, own)| before.unseen(&own))
                .map(|(from, days)| json!({"from": from, "days": days}))
        );
        if let Some(decided) = &vary.auto {
            let mut decided = decided.clone();
            // Said first: whether the stretch held was looked at before (it is no check then).
            if let (Some(before), false) = (&vary.before, decided["hold_from"].is_null()) {
                decided["hold_seen_before"] = json!({"searched": before.searched,
                    "held": before.held, "trials": before.trials});
                decided["unseen"] = unseen.clone();
            }
            out.insert("auto".into(), decided);
            notes.push(
                "auto: 振る名前と範囲は、言われたものではなく決めたものです。names は規則に書かれた数（同じ数字は1つの名前で、書かれた全部の所が一緒に動きます）で、範囲は書かれた値の半分から2倍（整数は整数のまま、2以上。比で均等に散らす）。left_out は振らなかった数と理由です（0 と 1、時刻・曜日・暦と比べる数、6つを超えた分、names に書かれなかった分）。範囲の決め方が違えば良い所も変わります: narrow の edges に端に当たった名前が出たら、その名前は範囲の外を見ていません。探すのは期間の初めから hold_from の手前まで、hold_from からは見つけた所を1回確かめるだけです。hold_seen_before が 0 でなければ、確かめる期間は同じ形の規則（数と、振る名前の選び方だけが違う規則）の以前の問い合わせですでに使われていて（searched は探す側、held は確かめる側、trials は値を決めて流した fx_trial・fx_trial_pairs）、確かめになりません。式そのものを書き替えた以前の問い合わせと、履歴の外で見たものは数えられません。names_from が rules のときは、script に `$名前` の宣言がなく、規則に書かれた数を拾っています（式の定数も候補に入ります。`$名前: 数` と `@range` を書くと、それだけが候補になります）。問い合わせの正規形（query）は、ここで決めた vary・sample・narrow・hold を書き下したものなので、それを書き替えれば自分で決め直せます"
                    .to_owned(),
            );
        }
        if let Some(before) = &vary.before {
            out.insert(
                "tried_before".into(),
                json!({"queries": before.queries, "runs": before.runs,
                    "added_at_most": before.added_most,
                    "lines_unreadable": before.lines_unreadable}),
            );
            notes.push(
                "tried_before は、問い合わせの履歴にある、同じ規則（frame・let・long・short が書いたとおり同じ。値・範囲・ペア・期間・費用が違っても同じ規則）の fx_trial_vary のうち、成功した別の問い合わせの数（queries）と、その最初の通りの合計（runs）、refine・narrow の段が足した通りの上限の合計（added_at_most。実際に足した数は履歴に残していません）です。今回の通りは入っていません。成績の良い値を選ぶときは、今回の通りにこれを足した数だけ試したものとして読みます。lines_unreadable は読めなかった履歴の行で、0 でなければ数え漏れがあります。規則の式を少しでも書き替えると別の規則として数えます"
                    .to_owned(),
            );
            if let Some(hold) = out.get_mut("hold") {
                hold["looks_before"] = json!({"searched": before.searched, "held": before.held, "trials": before.trials});
                hold["unseen"] = unseen.clone();
                notes.push(
                    "hold.looks_before は、同じ形の規則（frame・let・long・short の式が、数と振る名前を除いて同じ）の以前の問い合わせのうち、今回確かめた期間と重なる日を、探す側で使ったもの（searched）、確かめる側で見たもの（held）、値を決めて流した fx_trial・fx_trial_pairs（trials。同じ問い合わせの流し直しは1つ）の数です。どれも 0 なら、履歴の上ではこの期間は初めて見ています。hold.unseen は、同じ形の規則の以前の問い合わせがどれも見ていない最初の日（from、日本時間）と、そこから期間の終わりまでの暦の日数（days。取引日の数ではありません）で、残っていなければ null です。0 でなければ、その期間を見て選んだ値や範囲が今回に入っているかもしれません。式を書き替えた問い合わせと、履歴の外（ほかのツール）で見たものは入りません"
                        .to_owned(),
                );
            }
        }
        out.insert("notes".into(), json!(notes));
        Ok(Value::Object(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_threads_stay_within_the_rooms_less_the_caller() {
        // Wanted 3: a host of one room, or two, runs none or one beside its own.
        assert_eq!(plain_threads(3, 1), 0);
        assert_eq!(plain_threads(3, 2), 1);
        assert_eq!(plain_threads(3, 4), 3);
        assert_eq!(plain_threads(3, 64), 3);
        assert_eq!(plain_threads(0, 8), 0);
    }

    #[test]
    fn making_on_several_threads_gives_the_sequential_answer() {
        // Many enough to be shared out, and a count that does not divide by the threads.
        for count in [0, 1, 63, 64, 65, 1_001] {
            let made = make_all(count, Helpers::Plain, |i| Ok(i * 3)).unwrap();
            assert_eq!(
                made,
                (0..count).map(|i| i * 3).collect::<Vec<_>>(),
                "{count}"
            );
            // With no job, no lane is free: the one thread.
            let alone = make_all(count, Helpers::Lanes, |i| Ok(i * 3)).unwrap();
            assert_eq!(alone, made, "{count}");
        }
    }

    #[test]
    fn making_on_several_threads_tells_the_first_failure_by_place() {
        let fail = |i: usize| {
            if i == 700 || i == 70 {
                Err(QqlError::new("QQL_INVALID_QUERY", format!("at {i}")))
            } else {
                Ok(i)
            }
        };
        let error = make_all(1_000, Helpers::Plain, fail).unwrap_err();
        assert_eq!(error.message, "at 70");
    }

    fn swept(refine: Value) -> FxTrialVary {
        compile(&json!({
            "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "m1", "from": "2024-03-18", "to": "2024-03-22",
            "slippage_bps": 0,
            "let": {"fast": "ema(m.close, n, start=first)", "slow": "ema(m.close, k, start=first)"},
            "long": {"entry": "fast > slow", "exit": "fast < slow", "stop_loss": "w"},
            "vary": [
                {"name": "n", "values": [4, 8, 12]},
                {"name": "k", "values": [20, 40]},
                {"name": "w", "values": [0.001, 0.003]},
            ],
            "refine": refine,
        }))
        .unwrap()
    }

    /// The result of a run as [`Rows::add`] reads it.
    fn said(trades: u64, sum_pips: f64) -> Value {
        json!({"asset": "fx", "pair": "USD_JPY", "pip_size": 0.01, "frame": "m1",
            "summary": {"all": {"trades": trades, "sum_pips": sum_pips}}})
    }

    /// The runs that differ only in a number of the rules hold the programs of their
    /// expressions once, not a copy each: a search of 10,000 runs of a script of many names
    /// held 4 GB of copies (2026-12-06, s47).
    #[test]
    fn runs_that_differ_in_a_rule_share_their_programs() {
        let vary = swept(Value::Null);
        let runs = vary.runs().unwrap();
        let (a, b) = (&runs[0], &runs[1]);
        assert_eq!(a.0[..2], b.0[..2]);
        assert_ne!(a.0[2], b.0[2]);
        let (a, b) = (a.1.programs(), b.1.programs());
        assert!(!a.is_empty());
        assert_eq!(a.len(), b.len());
        assert!(a.iter().zip(b).all(|(a, b)| a.is_shared_with(b)));
        // Another mean: other programs.
        let c = runs[2].1.programs();
        assert!(!a.iter().zip(c).all(|(a, c)| a.is_shared_with(c)));
    }

    /// A stage goes around the point whose neighbourhood did best, with the values halfway
    /// to the next values tried: whole where the name's values are whole, never one tried.
    #[test]
    fn refine_tries_the_values_between_around_the_point_of_the_best_neighbourhood() {
        let vary = swept(json!({"around": 1, "stages": 3, "min_trades": 5}));
        assert_eq!(vary.points.len(), 12);
        // 12 of the grid, and 3 stages around 1 point of 3 names: 26 a stage at most.
        assert_eq!(vary.max_runs, 12 + 3 * 26);
        assert_eq!(
            vary.canonical["refine"],
            json!({"by": "sum_pips", "stages": 3, "around": 1, "min_trades": 5})
        );
        let mut rows = Rows::default();
        for chosen in &vary.points {
            let (n, k, w) = (
                chosen[0].as_f64().unwrap(),
                chosen[1].as_f64().unwrap(),
                chosen[2].as_f64().unwrap(),
            );
            // Level and high around n = 8, k = 40; one lone peak with too few trades, and
            // one lone peak with enough of them but low neighbours.
            let pips = match (n as u32, k as u32, (w * 1000.0).round() as u32) {
                (4, 20, 1) => 500.0,
                (12, 20, 1) => 90.0,
                (8, 40, _) => 60.0,
                (_, 40, _) => 50.0,
                _ => -20.0,
            };
            let trades = if (n as u32, k as u32, (w * 1000.0).round() as u32) == (4, 20, 1) {
                2
            } else {
                30
            };
            rows.add(&vary, chosen, &said(trades, pips));
        }
        assert_eq!(Rows::columns(&vary)[..4], ["stage", "n", "k", "w"]);
        let more = rows.refine(&vary).unwrap();
        // Around (8, 40, 0.001): 60 itself, and 50 the median with its neighbours (60, 60,
        // 50, 50, -20). The lone 90 has -20s beside it, the 500 has too few trades, and
        // (8, 20, 0.001) between them is -20 itself.
        assert_eq!(rows.stages()[0]["stage"], 1);
        assert_eq!(rows.stages()[0]["around"], json!([[8, 40, 0.001]]));
        assert_eq!(rows.stages()[0]["runs"], more.len());
        // n: 6, 8, 10; k: 30, 40; w: 0.001, 0.002: 12 less the point itself.
        assert_eq!(more.len(), 11);
        assert_eq!(more[0], json!([6, 30, 0.001]).as_array().unwrap().clone());
        assert!(
            more.iter()
                .all(|chosen| chosen[0].is_i64() && chosen[1].is_i64())
        );
        assert!(more.iter().any(|chosen| chosen[2] == json!(0.002)));
        for chosen in &more {
            rows.add(&vary, chosen, &said(30, 10.0));
        }
        assert_eq!(rows.since(12)[0][0], 1);
        // The next stage does not go around the same point again.
        let again = rows.refine(&vary).unwrap();
        assert_ne!(rows.stages()[1]["around"], json!([[8, 40, 0.001]]));
        assert!(!again.is_empty());
        let answer = rows.answer(&vary).unwrap();
        assert_eq!(answer["total_runs"], 23);
        assert_eq!(answer["refine"]["done"].as_array().unwrap().len(), 2);
    }

    /// The points of `sample` are spread over every range: each tenth of each name's range
    /// holds its share of them, whole numbers are whole, and a seed gives its points again.
    #[test]
    fn the_points_of_a_sample_are_spread_over_every_range() {
        let ranges: Vec<Range> = [
            json!({"name": "a", "from": 0, "to": 10}),
            json!({"name": "b", "from": 10, "to": 1000, "scale": "log"}),
            json!({"name": "c", "from": 2, "to": 60, "whole": true}),
            json!({"name": "d", "from": 240, "to": 420, "step": 15}),
        ]
        .iter()
        .map(|axis| Range::of("x", axis.as_object().unwrap()).unwrap())
        .collect();
        let asked = Sample::of(&json!({"runs": 400})).unwrap();
        let points = asked.points(&ranges);
        assert_eq!(points.len(), 400);
        assert_eq!(points, asked.points(&ranges));
        assert_ne!(
            points,
            Sample::of(&json!({"runs": 400, "seed": 2}))
                .unwrap()
                .points(&ranges)
        );
        let of = |axis: usize| -> Vec<f64> {
            points.iter().map(|p| p[axis].as_f64().unwrap()).collect()
        };
        // 40 of 400 in each tenth, give or take a few.
        for tenth in 0..10 {
            let (low, high) = (tenth as f64, tenth as f64 + 1.0);
            let linear = of(0).iter().filter(|v| (low..high).contains(*v)).count();
            assert!((36..=44).contains(&linear), "tenth {tenth}: {linear}");
            // By the ratio: a tenth of the way from 10 to 1000 is a factor of 10^0.2.
            let (low, high) = (10f64.powf(1.0 + 0.2 * low), 10f64.powf(1.0 + 0.2 * high));
            let log = of(1).iter().filter(|v| (low..high).contains(*v)).count();
            assert!((36..=44).contains(&log), "tenth {tenth}: {log}");
        }
        assert!(points.iter().all(|p| p[2].is_i64() && p[3].is_i64()));
        assert!(of(2).iter().all(|v| (2.0..=60.0).contains(v)));
        assert!(
            of(3)
                .iter()
                .all(|v| (v - 240.0) % 15.0 == 0.0 && (240.0..=420.0).contains(v))
        );
        // Two names together: every quarter of the square of the first two holds its share.
        for (x, y) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            let held = points
                .iter()
                .filter(|p| {
                    (p[0].as_f64().unwrap() >= 5.0) == (x == 1)
                        && (p[1].as_f64().unwrap() >= 100.0) == (y == 1)
                })
                .count();
            assert!((90..=110).contains(&held), "{x} {y}: {held}");
        }
        // Whole numbers of a narrow range bring points together: each once.
        let narrow = [Range::of(
            "x",
            json!({"from": 1, "to": 3, "whole": true})
                .as_object()
                .unwrap(),
        )
        .unwrap()];
        assert_eq!(asked.points(&narrow).len(), 3);
        for wrong in [
            json!({"from": 3, "to": 3}),
            json!({"from": 0, "to": 3, "scale": "log"}),
            json!({"from": 0.5, "to": 3, "whole": true}),
            json!({"from": 0, "to": 3, "step": 0}),
            json!({"from": 0, "to": 3, "values": [1, 2]}),
        ] {
            assert!(
                Range::of("x", wrong.as_object().unwrap()).is_err(),
                "{wrong}"
            );
        }
        for wrong in [
            json!({}),
            json!({"runs": 1}),
            json!({"runs": 10_001}),
            json!({"runs": 10, "x": 1}),
        ] {
            assert!(Sample::of(&wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn refine_is_checked_and_a_query_without_it_is_what_it_was() {
        let plain = compile(&json!({
            "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "m1", "from": "2024-03-18", "to": "2024-03-22",
            "slippage_bps": 0,
            "let": {"fast": "ema(m.close, n, start=first)"},
            "long": {"entry": "m.close > fast", "exit": "m.close < fast"},
            "vary": [{"name": "n", "values": [4, 8]}],
        }))
        .unwrap();
        assert!(plain.refine.is_none());
        assert_eq!(plain.max_runs, 2);
        assert!(plain.canonical.get("refine").is_none());
        assert_eq!(Rows::columns(&plain)[0], "n");
        for bad in [
            json!({"by": "best"}),
            json!({"stages": 0}),
            json!({"stages": 4}),
            json!({"around": 6}),
            json!({"min_trades": -1}),
            json!({"other": 1}),
            json!(true),
        ] {
            let mut query = swept(json!({})).canonical;
            query["refine"] = bad.clone();
            assert_eq!(
                compile(&query).err().map(|e| e.code),
                Some("QQL_INVALID_QUERY"),
                "{bad}"
            );
        }
    }

    /// A name is put where an expression reads it: not in a quoted text, a field, a call's
    /// name or a named argument's name.
    /// What a query tried is read from its canonical form: the rules make the family, the
    /// values, the pairs and the period do not; the stretch held is counted as looked at by
    /// the queries that tried or held days of it.
    #[test]
    fn what_was_tried_before_is_read_from_the_queries_of_the_same_rules() {
        let query = |change: &dyn Fn(&mut Value)| {
            let mut query = json!({
                "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "m5",
                "from": "2024-01-01", "to": "2024-07-01",
                "let": {"fast": "ema(m.close, n, start=first)"},
                "long": {"entry": "m.close > fast", "exit": "m.close < fast"},
                "vary": [{"name": "n", "values": [5, 8, 13]}],
            });
            change(&mut query);
            query
        };
        let grid = tried(&query(&|_| {})).unwrap();
        assert_eq!((grid.runs, grid.added_most), (3, 0));
        assert_eq!(grid.held, None);
        let sampled = |hold: Option<&str>, to: &str| {
            tried(&query(&|q| {
                q["asset"] = json!("gmo.fx.eurjpy.m1");
                q["to"] = json!(to);
                q["vary"] = json!([{"name": "n", "from": 3.0, "to": 30.0, "whole": true}]);
                q["sample"] = json!({"runs": 40, "seed": 1});
                q["narrow"] = json!({"by": "mean_return", "stages": 2, "around": 3,
                    "runs": 20, "min_trades": 20});
                if let Some(hold) = hold {
                    q["hold"] = json!({"from": hold, "all": false});
                }
            }))
            .unwrap()
        };
        let own = sampled(Some("2024-05-01"), "2024-07-01");
        assert_eq!(own.family, grid.family);
        assert_eq!((own.runs, own.added_most), (40, 40));
        let refined = tried(&query(&|q| {
            q["refine"] = json!({"by": "sum_pips", "stages": 2, "around": 3, "min_trades": 1});
        }))
        .unwrap();
        assert_eq!(refined.added_most, 2 * 3 * 2);
        let other = tried(&query(&|q| q["long"]["exit"] = json!("m.close < fast - 1"))).unwrap();
        assert_ne!(other.family, grid.family);
        assert_eq!(tried(&json!({"kind": "fx_trial"})), None);
        assert_eq!(tried(&query(&|q| q["from"] = json!(3))), None);

        let mut before = Before::default();
        // The grid tried the days held; one that ended before them did not; one held them.
        before.add(&own, &grid);
        before.add(&own, &sampled(None, "2024-05-01"));
        before.add(&own, &sampled(Some("2024-06-01"), "2024-06-15"));
        // The same rules with another name varied, and a trial of chosen values of them:
        // one shape. Their looks at the days held are counted, their runs are not.
        let named = tried(&query(&|q| {
            q["let"]["fast"] = json!("ema(m.close, bars, start=first)");
            q["vary"] = json!([{"name": "bars", "values": [3, 5]}]);
        }))
        .unwrap();
        assert_ne!(named.family, own.family);
        assert_eq!(named.shape, own.shape);
        assert_ne!(other.shape, own.shape);
        before.add_looks(&own, &named);
        let chosen = |from: &str, to: &str| {
            let mut one = query(&|q| {
                q["let"]["fast"] = json!("ema(m.close, 17, start=first)");
                q["from"] = json!(from);
                q["to"] = json!(to);
            });
            one["kind"] = json!("fx_trial");
            one.as_object_mut().unwrap().remove("vary");
            trial_shape(&one).unwrap()
        };
        let (period, of) = chosen("2024-04-01", "2024-06-01");
        assert_eq!(of, own.shape, "{of}");
        before.add_trial(&own, period);
        before.add_trial(&own, chosen("2024-03-01", "2024-05-01").0);
        assert_eq!(trial_shape(&json!({"kind": "fx_trial_vary"})), None);
        assert_eq!(
            before,
            Before {
                queries: 3,
                runs: 3 + 40 + 40,
                added_most: 80,
                lines_unreadable: 0,
                searched: 3,
                held: 1,
                trials: 1,
                seen_to: before.seen_to,
            }
        );
        // What the earlier ones saw ends where the latest of them ends: nothing of the
        // period of `own` is left unseen unless it ends later.
        assert!(before.seen_to.is_some());
        let untouched = Before::default();
        let (first, days) = untouched.unseen(&own).unwrap();
        // A trial that ended on 2024-06-01 leaves the days from then to 2024-07-01.
        let mut partly = Before::default();
        partly.add_trial(&own, chosen("2024-04-01", "2024-06-01").0);
        assert_eq!(partly.unseen(&own), Some(("2024-06-01".to_owned(), 30)));
        assert!(days > 30 && first.as_str() < "2024-06-01");
        // One that saw to the end leaves none.
        partly.add_trial(&own, chosen("2024-04-01", "2024-07-01").0);
        assert_eq!(partly.unseen(&own), None);
        // Without `hold` nothing is held to look at.
        let mut plain = Before::default();
        plain.add(&grid, &own);
        assert_eq!((plain.searched, plain.held), (0, 0));
    }

    /// `day_ratio` counts the days without a trade as 0, and says nothing of a period it
    /// cannot be read on.
    #[test]
    fn day_ratio_is_the_mean_of_the_days_over_their_deviation() {
        // 2, 1, 0, 0: mean 0.75, variance (5 - 4 × 0.5625) / 3.
        let ratio = day_ratio(4, [2.0, 1.0].into_iter()).unwrap();
        assert!(
            (ratio - 0.75 / (2.75f64 / 3.0).sqrt()).abs() < 1e-12,
            "{ratio}"
        );
        assert!(day_ratio(4, [-2.0, -1.0].into_iter()).unwrap() < 0.0);
        assert_eq!(day_ratio(1, [2.0].into_iter()), None);
        assert_eq!(day_ratio(5, std::iter::empty()), None);
        assert_eq!(day_ratio(2, [1.0, 1.0].into_iter()), None);
    }

    #[test]
    fn a_name_is_put_only_where_an_expression_reads_it() {
        let chosen: BTreeMap<String, String> = [("n".to_owned(), "8".to_owned())].into();
        let mut rules = json!({
            "fast": "ema(m.close, n, start=\"n\") + m.n + n(1) + f(n=2)",
            "max_bars": 5,
        });
        put(&mut rules, &chosen);
        assert_eq!(
            rules["fast"],
            "ema(m.close, (8), start=\"n\") + m.n + n(1) + f(n=2)"
        );
        assert_eq!(rules["max_bars"], 5);
        // A name alone is the number.
        let mut width = json!({"stop_loss": " n ", "entry": "x > n"});
        put(&mut width, &chosen);
        assert_eq!(width, json!({"stop_loss": 8, "entry": "x > (8)"}));
        // A value with a point stays one.
        let part: BTreeMap<String, String> = [("n".to_owned(), "0.5".to_owned())].into();
        let mut width = json!({"stop_loss": "n"});
        put(&mut width, &part);
        assert_eq!(width, json!({"stop_loss": 0.5}));
        // A time of `hours` is the name's value in minutes since 00:00.
        let minutes: BTreeMap<String, String> = [("n".to_owned(), "570".to_owned())].into();
        let mut hours = json!({"entry_jst": [["n", "02:00"]], "flat_jst": " n "});
        put_times(&mut hours, &minutes).unwrap();
        assert_eq!(
            hours,
            json!({"entry_jst": [["09:30", "02:00"]], "flat_jst": "09:30"})
        );
        for wrong in ["1440", "9.5", "-1"] {
            let wrong: BTreeMap<String, String> = [("n".to_owned(), wrong.to_owned())].into();
            let mut hours = json!({"flat_jst": "n"});
            assert_eq!(
                put_times(&mut hours, &wrong).unwrap_err().code,
                "QQL_INVALID_QUERY"
            );
        }
    }
}
