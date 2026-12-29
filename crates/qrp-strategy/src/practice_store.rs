//! Saved practices (docs/spec/practice.md §7): `practices/p<n>/1.json` holds the definition
//! (written once, through [`qrp_data::versions`]: a copy of the Strategy as it was when the
//! practice began, with its Feature calls expanded, so that later edits or deletion of the
//! Strategy do not change it), `decisions.ndjson` the person's choices (appended line by
//! line, never rewritten), `finished` the time and day it ended, `deleted` its deletion
//! (the files stay), `area/` the result of the finished practice, and
//! `practices/advance.lock` (`flock`) keeps writes one at a time across processes.
//!
//! Nothing here reads a day after the day the person is at: [`ask`] stops at the first
//! undecided day, and the result is made only by [`finish`], for a day all of whose
//! decisions are made.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use qrp_data::versions::{StoreError, VersionStore};
use qrp_data::{BarColumns, CumulativeFactors, Date, View};
use qrp_dsl::ParamValue;
use qrp_engine::{Costs, Decimal};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::area::{EquityPoint, PreviewArea, Summary};
use crate::definition::{Definition, Threshold};
use crate::ndjson;
use crate::practice::{Decisions, Pick, PracticeRun, Question, Step, Unmatched, practice_step};
use crate::preview::{Holding, PreviewError, PreviewRequest, sessions};
use crate::providers::Provider;
use crate::run_params::{SettingsRecord, parameter_values};

/// The Strategy as the practice runs it: a copy of the definition (the Feature calls
/// expanded). No version number: the practice is identified by `strategy_id`, the time the
/// copied version was saved and the digest of the copy.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct DefinitionCopy {
    pub declarations: String,
    pub filter: Option<String>,
    pub entry: String,
    pub exit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_held: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_signal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_threshold: Option<f64>,
    pub entry_threshold: Threshold,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit1_ratio: Option<f64>,
    /// The ratios of the later stages (`exit2` to `exit4`; their conditions are in `exit1`).
    /// Not written for a one-stage Exit, so the copy of one is the bytes it was.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exit_more_ratios: Vec<Option<f64>>,
    /// The parameters only a `chart(…)` of the script reads ([`Definition::chart_reads`]).
    /// Not written when there are none, so the copy of a Strategy whose charts read no
    /// parameter of their own is the bytes it was (and its digest).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chart_reads: Vec<String>,
    /// Read only: a practice created before the holding limit left the Strategy keeps the
    /// value it was created with ([`PracticeDefinition::holding`] reads it when the practice's
    /// settings have none). New practices do not write it, and the copy's digest is that of the
    /// bytes as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_positions: Option<u32>,
    /// Read only, as `max_positions` (the cap per instrument is gone; the engine ignores it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_position_ratio: Option<f64>,
    /// Read only: a practice created before the minimum lots left the Strategy keeps the
    /// value it was created with (it is also in the practice's settings, which a run reads).
    /// New practices do not write it, and the copy's digest is that of the bytes as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_purchasable_lots: Option<u64>,
}

impl From<&Definition> for DefinitionCopy {
    fn from(d: &Definition) -> DefinitionCopy {
        DefinitionCopy {
            declarations: d.declarations.clone(),
            filter: d.filter.clone(),
            entry: d.entry.clone(),
            selection: d.selection.clone(),
            exit: d.exit.clone(),
            exit_held: d.exit_held.clone(),
            exit1: d.exit1.clone(),
            exit_signal: d.exit_signal.clone(),
            exit_threshold: d.exit_threshold,
            entry_threshold: d.entry_threshold.clone(),
            exit1_ratio: d.exit1_ratio,
            exit_more_ratios: d.exit_more_ratios.clone(),
            chart_reads: d.chart_reads.clone(),
            max_positions: None,
            max_position_ratio: None,
            minimum_purchasable_lots: None,
        }
    }
}

impl DefinitionCopy {
    /// The definition the copy means. A copy made before the Exit was split in two has the terms
    /// that read the position in `exit`: they are the held-only column (it never stopped a buy),
    /// so the copy, never rewritten, runs as it did (strategy.md §4.5).
    pub fn definition(&self) -> Definition {
        crate::script::move_held_terms(&self.as_written())
    }

    fn as_written(&self) -> Definition {
        Definition {
            exit_signal: self.exit_signal.clone(),
            exit_threshold: self.exit_threshold,
            declarations: self.declarations.clone(),
            filter: self.filter.clone(),
            entry: self.entry.clone(),
            selection: self.selection.clone(),
            exit: self.exit.clone(),
            exit_held: self.exit_held.clone(),
            exit1: self.exit1.clone(),
            exit1_ratio: self.exit1_ratio,
            exit_more_ratios: self.exit_more_ratios.clone(),
            chart_reads: self.chart_reads.clone(),
            entry_threshold: self.entry_threshold.clone(),
        }
    }

    /// SHA-256 (hex) of the copy as written.
    pub fn digest(&self) -> String {
        let bytes = serde_json::to_vec(self).unwrap_or_default();
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// One practice as created (never changed afterwards).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct PracticeDefinition {
    pub practice_id: String,
    pub strategy_id: String,
    /// The name of the Strategy when the practice began.
    pub name: String,
    /// When the copied version of the Strategy was saved (UTC, RFC 3339).
    pub strategy_saved_at: String,
    /// The digest of [`PracticeDefinition::definition`].
    pub definition_digest: String,
    pub definition: DefinitionCopy,
    /// Every declared parameter's value, as the Preview request takes them.
    pub parameters: Map<String, Value>,
    /// The first and the last decision day (`YYYY-MM-DD`).
    pub from: String,
    pub to: String,
    /// Yen, as a decimal string.
    pub initial_cash: String,
    pub commission_rate: f64,
    pub slippage_bps: f64,
    pub provider: Provider,
    pub settings: SettingsRecord,
    /// Whether the screen hides the instruments' names and codes.
    pub blind: bool,
    /// Whether an earlier practice of the same Strategy covers a day of this one (the
    /// person may remember its answers).
    pub repeat: bool,
    /// UTC, RFC 3339.
    pub created_at: String,
}

impl PracticeDefinition {
    pub fn from_day(&self) -> Result<Date, PracticeError> {
        Date::parse(&self.from).ok_or_else(|| corrupt(&self.practice_id))
    }

    pub fn to_day(&self) -> Result<Date, PracticeError> {
        Date::parse(&self.to).ok_or_else(|| corrupt(&self.practice_id))
    }

    /// What the practice holds: its settings' limit, or for a practice created before the limit
    /// left the Strategy, the one its copy carries (not with a holding rule, as it ran: a rule
    /// held no limit).
    pub fn holding(&self) -> Holding {
        let mut holding = self.settings.holding();
        if holding.max_positions.is_none()
            && holding.add_buy.is_none()
            && holding.reserve_ratio.is_none()
        {
            holding.max_positions = self.definition.max_positions;
        }
        holding
    }

    /// The Preview request of the practice up to `to`.
    pub fn request(&self, to: Date) -> Result<PreviewRequest, PracticeError> {
        Ok(PreviewRequest {
            holding: self.holding(),
            from: self.from_day()?,
            to,
            initial_cash: self
                .initial_cash
                .parse::<Decimal>()
                .map_err(|_| corrupt(&self.practice_id))?,
            costs: Costs {
                commission_rate: self.commission_rate,
                slippage_bps: self.slippage_bps,
                withholding_tax: self.settings.withholding_tax,
            },
            settings: self.settings.clone().into(),
            sizing: crate::providers::TACHIBANA,
            provider: self.provider,
            record_volume: false,
        })
    }
}

/// A practice and how it ended.
#[derive(Clone, PartialEq, Debug)]
pub struct Practice {
    pub definition: PracticeDefinition,
    pub finished: Option<Finished>,
}

/// The end of a practice.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Finished {
    /// UTC, RFC 3339.
    pub finished_at: String,
    /// The last decision day of the practice (the day it was stopped at, or its last day).
    pub end_day: String,
}

/// Who recorded a line, and when.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Stamp {
    /// UTC, RFC 3339.
    pub decided_at: String,
    pub build_id: String,
    /// The Data Plane's view number.
    pub view: u64,
}

/// A candidate as shown to the person.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Shown {
    pub instrument_id: String,
    pub rank: u32,
    /// Yen, as a decimal string; none when the close is not a price.
    pub lot_cost: Option<String>,
}

/// The person's answer about one candidate.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ChoiceRecord {
    pub instrument_id: String,
    pub choice: PickRecord,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickRecord {
    Buy,
    Pass,
}

impl From<PickRecord> for Pick {
    fn from(p: PickRecord) -> Pick {
        match p {
            PickRecord::Buy => Pick::Buy,
            PickRecord::Pass => Pick::Pass,
        }
    }
}

/// One line of `decisions.ndjson`.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Record {
    /// The person decided a day: what was shown and what they chose.
    Decision {
        day: String,
        #[serde(flatten)]
        stamp: Stamp,
        cash: String,
        free_slots: Option<usize>,
        holdings: usize,
        shown: Vec<Shown>,
        choices: Vec<ChoiceRecord>,
    },
    /// The person stands aside from `day` for `days` sessions (`None`: until they resume).
    StandAside {
        day: String,
        #[serde(flatten)]
        stamp: Stamp,
        days: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// The person comes back on `day`: a stand-aside open until then ends the day before.
    Resume {
        day: String,
        #[serde(flatten)]
        stamp: Stamp,
    },
}

impl Record {
    /// The candidates of a decision the person gave no answer to: not asked ("未提示",
    /// `HUMAN_UNASKED`), because the free slots were bought before the person got to them. They
    /// are neither bought nor passed (a pass is an answer, `choices`), and nothing writes a pass
    /// for them. Empty for the other lines.
    pub fn unshown(&self) -> Vec<&Shown> {
        match self {
            Record::Decision { shown, choices, .. } => shown
                .iter()
                .filter(|s| !choices.iter().any(|c| c.instrument_id == s.instrument_id))
                .collect(),
            _ => Vec::new(),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct PracticeError {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for PracticeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for PracticeError {}

impl From<PreviewError> for PracticeError {
    fn from(error: PreviewError) -> PracticeError {
        PracticeError {
            code: error.code,
            message: error.message,
        }
    }
}

fn error(code: &'static str, message: impl Into<String>) -> PracticeError {
    PracticeError {
        code,
        message: message.into(),
    }
}

fn store_error(e: StoreError) -> PracticeError {
    match e {
        StoreError::NotFound => error("PRACTICE_NOT_FOUND", "指定した練習はありません"),
        other => error("PRACTICE_STORE_UNAVAILABLE", other.to_string()),
    }
}

fn io_error(what: &str) -> impl FnOnce(io::Error) -> PracticeError + '_ {
    move |e| error("PRACTICE_STORE_UNAVAILABLE", format!("{what}: {e}"))
}

fn corrupt(practice_id: &str) -> PracticeError {
    error(
        "PRACTICE_STORE_UNAVAILABLE",
        format!("{practice_id} の記録を読めません"),
    )
}

const DECISIONS: &str = "decisions.ndjson";
const FINISHED: &str = "finished";
const DELETED: &str = "deleted";
const AREA: &str = "area";
const LOCK: &str = "advance.lock";

pub struct PracticeStore {
    dir: PathBuf,
    store: VersionStore,
}

impl PracticeStore {
    pub fn new(data_root: &Path) -> PracticeStore {
        let dir = data_root.join("practices");
        PracticeStore {
            store: VersionStore::new(dir.clone(), 'p'),
            dir,
        }
    }

    /// Every practice that was not deleted, by number.
    pub fn list(&self) -> Result<Vec<Practice>, PracticeError> {
        self.store
            .ids()
            .map_err(store_error)?
            .iter()
            .filter(|id| !self.dir.join(id).join(DELETED).exists())
            .map(|id| self.get(id))
            .collect()
    }

    /// A deleted practice is not found.
    pub fn get(&self, practice_id: &str) -> Result<Practice, PracticeError> {
        // `is_deleted` looks at the id's form before it makes a path of it.
        if self.store.is_deleted(practice_id) {
            return Err(store_error(StoreError::NotFound));
        }
        let definition: PracticeDefinition =
            self.store.read(practice_id, 1).map_err(store_error)?;
        if definition.practice_id != practice_id {
            return Err(corrupt(practice_id));
        }
        let finished = match fs::read(self.dir.join(practice_id).join(FINISHED)) {
            Ok(bytes) => Some(serde_json::from_slice(&bytes).map_err(|_| corrupt(practice_id))?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(io_error("read the end of a practice")(e)),
        };
        Ok(Practice {
            definition,
            finished,
        })
    }

    /// Saves a new practice; `make(practice_id)` builds its definition.
    pub fn create(
        &self,
        make: impl Fn(&str) -> PracticeDefinition,
    ) -> Result<PracticeDefinition, PracticeError> {
        self.store
            .append(None, |id, _| make(id))
            .map_err(store_error)
    }

    /// Deletes a practice at `at`: it is no longer listed or found. The files stay (the
    /// store only appends; its number is not reused). Deleting again is `NotFound`.
    pub fn delete(&self, practice_id: &str, at: &str) -> Result<(), PracticeError> {
        self.get(practice_id)?;
        let path = self.dir.join(practice_id).join(DELETED);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => file
                .write_all(at.as_bytes())
                .and_then(|()| file.sync_all())
                .map_err(io_error("write the deletion of a practice")),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                Err(store_error(StoreError::NotFound))
            }
            Err(e) => Err(io_error("write the deletion of a practice")(e)),
        }
    }

    /// The recorded lines, oldest first.
    pub fn records(&self, practice_id: &str) -> Result<Vec<Record>, PracticeError> {
        ndjson::read(&self.dir.join(practice_id).join(DECISIONS)).map_err(|e| match e {
            ndjson::ReadError::Io(e) => io_error("read the decisions")(e),
            ndjson::ReadError::Corrupt => corrupt(practice_id),
        })
    }

    fn append(&self, practice_id: &str, record: &Record) -> Result<(), PracticeError> {
        ndjson::append(&self.dir.join(practice_id).join(DECISIONS), record)
            .map_err(io_error("write the decisions"))
    }

    /// The result of the finished practice (a completed Preview area), when there is one.
    pub fn area(&self, practice_id: &str) -> PathBuf {
        self.dir.join(practice_id).join(AREA)
    }

    /// Runs `body` with the practices locked (across processes too).
    fn locked<T>(
        &self,
        body: impl FnOnce() -> Result<T, PracticeError>,
    ) -> Result<T, PracticeError> {
        fs::create_dir_all(&self.dir).map_err(io_error("create the practices"))?;
        let lock = File::create(self.dir.join(LOCK)).map_err(io_error("lock the practices"))?;
        lock.lock().map_err(io_error("lock the practices"))?;
        body()
    }

    /// Whether an earlier practice of `strategy_id` covers a day of `from..=to`.
    pub fn overlaps(&self, strategy_id: &str, from: Date, to: Date) -> Result<bool, PracticeError> {
        for practice in self.list()? {
            let d = &practice.definition;
            if d.strategy_id == strategy_id && d.from_day()? <= to && from <= d.to_day()? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// What the person has decided: the recorded lines as the run's input. `to` is the practice's
/// last day, where a stand-aside open until the person resumes ends.
pub fn decisions_of(
    view: &View,
    definition: &PracticeDefinition,
    records: &[Record],
) -> Result<Decisions, PracticeError> {
    let bad = || corrupt(&definition.practice_id);
    let (from, to) = (definition.from_day()?, definition.to_day()?);
    let calendar = sessions(view, from, to);
    let mut decisions = Decisions::default();
    // The stand-asides, the open ones with `None` as their end.
    let mut aside: Vec<(Date, Option<Date>)> = Vec::new();
    for record in records {
        match record {
            Record::Decision { day, choices, .. } => {
                let day = Date::parse(day).ok_or_else(bad)?;
                decisions.days.insert(
                    day,
                    choices
                        .iter()
                        .map(|c| (c.instrument_id.clone(), c.choice.into()))
                        .collect(),
                );
            }
            Record::StandAside { day, days, .. } => {
                let start = Date::parse(day).ok_or_else(bad)?;
                let end = days.and_then(|n| {
                    let first = calendar.iter().position(|&d| d >= start)?;
                    calendar.get(first + (n.max(1) as usize) - 1).copied()
                });
                // More days than the calendar has: until the practice's last day.
                let end = match (days, end) {
                    (Some(_), None) => Some(to),
                    (_, end) => end,
                };
                aside.push((start, end));
            }
            Record::Resume { day, .. } => {
                let back = Date::parse(day).ok_or_else(bad)?;
                for (start, end) in aside.iter_mut() {
                    if *start < back && end.is_none_or(|e| e >= back) {
                        *end = Some(Date(back.0 - 1));
                    }
                }
            }
        }
    }
    decisions.stand_aside = aside
        .into_iter()
        .map(|(start, end)| (start, end.unwrap_or(to)))
        .collect();
    Ok(decisions)
}

/// Where the person is.
#[derive(Clone, PartialEq, Debug)]
pub enum Progress {
    /// The first undecided day and what the person is asked there.
    Question(Question),
    /// Every day up to the practice's last day is decided. `outcomes` counts what became of
    /// the Strategy's signals over the days run (by outcome code), which says why no
    /// candidate was asked about when none was (e.g. `INSUFFICIENT_CURRENT_CASH`).
    Complete { outcomes: BTreeMap<String, u64> },
}

/// The state of an unfinished practice: the first day with new purchase candidates that the
/// recorded choices do not decide. It carries nothing of any later day, and no result.
pub fn ask(
    view: &View,
    data_root: &Path,
    practice_id: &str,
) -> Result<(Progress, Vec<Unmatched>), PracticeError> {
    let store = PracticeStore::new(data_root);
    let practice = store.get(practice_id)?;
    if practice.finished.is_some() {
        return Err(error("PRACTICE_FINISHED", "この練習は終了しています"));
    }
    asked(&store, view, &practice)
}

fn progress(step: Step) -> Progress {
    match step {
        Step::Question(question) => Progress::Question(question),
        Step::Finished(summary) => Progress::Complete {
            outcomes: summary.decisions.outcomes,
        },
    }
}

/// What the last [`ask`] of a practice found, kept while nothing it depends on changes: the
/// practice's records (their length; they are only appended to) and the Data Plane view. The
/// same question is asked again by the screen, by a decision's check of the day and by the
/// shadow holdings, and each ask is a run of the Preview.
struct Asked {
    records: u64,
    view: u64,
    progress: Progress,
    unmatched: Vec<Unmatched>,
    shadow: Option<Shadow>,
}

/// The practices' last asks, by data root and practice (a few; the oldest go first).
static ASKED: std::sync::Mutex<BTreeMap<String, Asked>> = std::sync::Mutex::new(BTreeMap::new());
const ASKED_KEPT: usize = 16;
/// How many times each practice's question was run (not found in [`ASKED`]); for the tests.
static ASK_RUNS: std::sync::Mutex<BTreeMap<String, u64>> = std::sync::Mutex::new(BTreeMap::new());

/// How many runs of the Preview the asks of `practice_id` have made in this process.
pub fn ask_runs(data_root: &Path, practice_id: &str) -> u64 {
    let key = asked_key(&PracticeStore::new(data_root), practice_id);
    ASK_RUNS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&key)
        .copied()
        .unwrap_or(0)
}

fn asked_key(store: &PracticeStore, practice_id: &str) -> String {
    format!("{}/{practice_id}", store.dir.display())
}

fn records_len(store: &PracticeStore, practice_id: &str) -> u64 {
    fs::metadata(store.dir.join(practice_id).join(DECISIONS)).map_or(0, |m| m.len())
}

/// The practice's state: the cached ask when its records and view are the same, else a run.
fn asked(
    store: &PracticeStore,
    view: &View,
    practice: &Practice,
) -> Result<(Progress, Vec<Unmatched>), PracticeError> {
    let id = &practice.definition.practice_id;
    let key = asked_key(store, id);
    // The length is read before the run: a record appended meanwhile makes the entry one
    // that no later length matches.
    let (records, number) = (records_len(store, id), view.number());
    {
        let cache = ASKED.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(a) = cache.get(&key)
            && a.records == records
            && a.view == number
        {
            return Ok((a.progress.clone(), a.unmatched.clone()));
        }
    }
    let (ran, scratch) = run(store, view, practice, practice.definition.to_day()?)?;
    let _ = fs::remove_dir_all(scratch);
    *ASK_RUNS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entry(key.clone())
        .or_default() += 1;
    let (progress, unmatched) = (progress(ran.step), ran.unmatched);
    let mut cache = ASKED.lock().unwrap_or_else(|p| p.into_inner());
    if cache.len() >= ASKED_KEPT && !cache.contains_key(&key) {
        cache.clear();
    }
    cache.insert(
        key,
        Asked {
            records,
            view: number,
            progress: progress.clone(),
            unmatched: unmatched.clone(),
            shadow: None,
        },
    );
    Ok((progress, unmatched))
}

/// The practice's run up to `to`, into a scratch area that is removed (kept as the area of
/// the practice only by [`finish`]); the area's path is returned for that.
fn run(
    store: &PracticeStore,
    view: &View,
    practice: &Practice,
    to: Date,
) -> Result<(PracticeRun, PathBuf), PracticeError> {
    let records = store.records(&practice.definition.practice_id)?;
    let decisions = decisions_of(view, &practice.definition, &records)?;
    let next = store
        .area(&practice.definition.practice_id)
        .with_extension("next");
    run_with(view, practice, to, &decisions, next)
}

/// [`run`] with `decisions` as the person's choices, into the scratch area `next`.
fn run_with(
    view: &View,
    practice: &Practice,
    to: Date,
    decisions: &Decisions,
    next: PathBuf,
) -> Result<(PracticeRun, PathBuf), PracticeError> {
    let definition = &practice.definition;
    let id = &definition.practice_id;
    let parameters = parameter_values(&definition.parameters).ok_or_else(|| corrupt(id))?;
    let named: Vec<(&str, ParamValue)> = parameters.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    let _ = fs::remove_dir_all(&next);
    fs::create_dir_all(&next).map_err(io_error("create the area of a practice"))?;
    let ran = practice_step(
        view,
        &definition.definition.definition(),
        &named,
        &definition.request(to)?,
        decisions,
        &next,
        |_| ControlFlow::Continue(()),
    );
    match ran {
        Ok(run) => Ok((run, next)),
        Err(e) => {
            let _ = fs::remove_dir_all(&next);
            Err(e.into())
        }
    }
}

/// What the day's BUY choices become in the allocation of the engine (the one Preview and
/// Paper use), before the open: which of the candidates the person chose to buy would be
/// ordered and how many shares, and whether that fills the free slots.
#[derive(Clone, PartialEq, Debug)]
pub struct Expected {
    pub day: Date,
    /// The free slots of the day (`None`: no holding limit, so there is no slot to fill).
    pub free_slots: Option<usize>,
    /// The candidates chosen to buy, in purchase order.
    pub buys: Vec<ExpectedBuy>,
    /// How many of them would be ordered with a quantity.
    pub ordered: usize,
    /// Whether the orders fill the free slots (the person need not go on to the later
    /// candidates).
    pub filled: bool,
}

/// One chosen BUY and what the allocation does with it.
#[derive(Clone, PartialEq, Debug)]
pub struct ExpectedBuy {
    pub instrument_id: String,
    /// The candidate's position in the day's purchase order.
    pub rank: u32,
    pub order: Option<ExpectedOrder>,
    /// The decision outcome code of the day when it is not ordered (`POSITION_LIMIT_REACHED`,
    /// `ALLOCATION_SHARE_INSUFFICIENT`, …).
    pub outcome: Option<String>,
}

/// An order the allocation submits, with what the open would do were it the day's close.
#[derive(Clone, PartialEq, Debug)]
pub struct ExpectedOrder {
    /// Shares and the fill price with the slippage; `None` when the estimate does not fill (no
    /// cash for one lot at that price).
    pub quantity: Option<u64>,
    pub price: Option<f64>,
}

/// The estimates kept while nothing they depend on changes (the records, the view, the day and
/// the choices): the screen asks while the person answers, and the decision that follows checks
/// the same choices.
static EXPECTED: std::sync::Mutex<BTreeMap<String, Expected>> =
    std::sync::Mutex::new(BTreeMap::new());
const EXPECTED_KEPT: usize = 64;
/// How many runs of the Preview the estimates of each practice have made in this process;
/// for the tests.
static EXPECT_RUNS: std::sync::Mutex<BTreeMap<String, u64>> =
    std::sync::Mutex::new(BTreeMap::new());

/// How many runs of the Preview [`expect`] has made for `practice_id` in this process.
pub fn expect_runs(data_root: &Path, practice_id: &str) -> u64 {
    let key = asked_key(&PracticeStore::new(data_root), practice_id);
    EXPECT_RUNS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&key)
        .copied()
        .unwrap_or(0)
}

/// What buying `picks` on the day the person is asked about (`day`) would order, from the
/// engine's own allocation: the Preview of the practice up to `day` with the recorded choices
/// and `picks` for `day`, whose pending orders are read (nothing after `day` is read). Nothing
/// is recorded. A candidate not picked is not asked (as when the slots are full).
pub fn expect(
    view: &View,
    data_root: &Path,
    practice_id: &str,
    day: Date,
    picks: &[(String, PickRecord)],
) -> Result<Expected, PracticeError> {
    let store = PracticeStore::new(data_root);
    let question = current_question(&store, view, practice_id, day)?;
    expect_in(&store, view, practice_id, &question, picks)
}

fn expect_in(
    store: &PracticeStore,
    view: &View,
    practice_id: &str,
    question: &Question,
    picks: &[(String, PickRecord)],
) -> Result<Expected, PracticeError> {
    for (k, (id, _)) in picks.iter().enumerate() {
        if !question.candidates.iter().any(|c| c.instrument_id == *id) {
            return Err(error(
                "PRACTICE_CHOICES_INVALID",
                format!("{id} はこの日の候補にありません"),
            ));
        }
        if picks[..k].iter().any(|(other, _)| other == id) {
            return Err(error(
                "PRACTICE_CHOICES_INVALID",
                format!("{id} の選択が2つあります"),
            ));
        }
    }
    let day = question.decision;
    // Only the buys decide what is ordered: a candidate passed over is withheld as one not asked.
    let mut buys: Vec<&str> = picks
        .iter()
        .filter(|(_, pick)| *pick == PickRecord::Buy)
        .map(|(id, _)| id.as_str())
        .collect();
    buys.sort_unstable();
    let key = format!(
        "{}|{}|{}|{day}|{}",
        asked_key(store, practice_id),
        records_len(store, practice_id),
        view.number(),
        buys.join(",")
    );
    if let Some(kept) = EXPECTED.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
        return Ok(kept.clone());
    }
    let practice = store.get(practice_id)?;
    let records = store.records(practice_id)?;
    let mut decisions = decisions_of(view, &practice.definition, &records)?;
    decisions.days.insert(
        day,
        picks
            .iter()
            .map(|(id, pick)| (id.clone(), (*pick).into()))
            .collect(),
    );
    let scratch = scratch_area(store, practice_id, "expect");
    *EXPECT_RUNS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entry(asked_key(store, practice_id))
        .or_default() += 1;
    let (ran, scratch) = run_with(view, &practice, day, &decisions, scratch)?;
    let read = match ran.step {
        Step::Finished(summary) => PreviewArea::open(&scratch)
            .and_then(|area| Ok((area.last_day_decisions()?, summary.open_orders)))
            .map_err(io_error("read the estimate of a day")),
        Step::Question(_) => Err(corrupt(practice_id)),
    };
    let _ = fs::remove_dir_all(&scratch);
    let (rows, orders) = read?;
    let mut buys: Vec<ExpectedBuy> = Vec::new();
    for c in &question.candidates {
        if !picks
            .iter()
            .any(|(id, pick)| *id == c.instrument_id && *pick == PickRecord::Buy)
        {
            continue;
        }
        let order = orders
            .iter()
            .find(|o| o.instrument_id == c.instrument_id && o.direction == "BUY")
            .map(|o| ExpectedOrder {
                quantity: o.estimated_quantity,
                price: o.estimated_price,
            });
        let outcome = match order {
            Some(_) => None,
            None => rows
                .iter()
                .find(|r| r.instrument_id == c.instrument_id)
                .map(|r| r.outcome.to_owned()),
        };
        buys.push(ExpectedBuy {
            instrument_id: c.instrument_id.clone(),
            rank: c.rank,
            order,
            outcome,
        });
    }
    let ordered = buys
        .iter()
        .filter(|b| b.order.as_ref().is_some_and(|o| o.quantity.is_some()))
        .count();
    let expected = Expected {
        day,
        free_slots: question.free_slots,
        filled: question
            .free_slots
            .is_some_and(|slots| slots > 0 && ordered >= slots),
        buys,
        ordered,
    };
    let mut cache = EXPECTED.lock().unwrap_or_else(|p| p.into_inner());
    if cache.len() >= EXPECTED_KEPT {
        cache.clear();
    }
    cache.insert(key, expected.clone());
    Ok(expected)
}

/// What the person answers for a day.
#[derive(Clone, PartialEq, Debug)]
pub struct Answer {
    pub choices: Vec<(String, PickRecord, Option<String>)>,
}

/// The answer in its short form: the first `answered` candidates of the purchase order, of which
/// `buys` are bought and the rest passed (the request is then as long as the buys, not the
/// candidates: a day can have thousands of candidates, and a request has a size limit).
/// `reasons` are the reasons given, by instrument. Anything outside the first `answered`
/// candidates, or named twice, is `PRACTICE_CHOICES_INVALID`; [`decide`] checks the rest.
pub fn expand_answer(
    view: &View,
    data_root: &Path,
    practice_id: &str,
    day: Date,
    answered: usize,
    buys: &[String],
    reasons: &BTreeMap<String, String>,
) -> Result<Answer, PracticeError> {
    let store = PracticeStore::new(data_root);
    let question = current_question(&store, view, practice_id, day)?;
    let Some(first) = question.candidates.get(..answered) else {
        return Err(error(
            "PRACTICE_CHOICES_INVALID",
            format!(
                "答えた件数 {answered} が候補 {} 件を超えています",
                question.candidates.len()
            ),
        ));
    };
    let mut bought: BTreeMap<&str, ()> = BTreeMap::new();
    for id in buys {
        if bought.insert(id.as_str(), ()).is_some() {
            return Err(error(
                "PRACTICE_CHOICES_INVALID",
                format!("{id} の選択が2つあります"),
            ));
        }
    }
    let inside = |id: &str| first.iter().any(|c| c.instrument_id == id);
    if let Some(id) = buys
        .iter()
        .map(String::as_str)
        .chain(reasons.keys().map(String::as_str))
        .find(|id| !inside(id))
    {
        return Err(error(
            "PRACTICE_CHOICES_INVALID",
            format!("{id} は答えた先頭 {answered} 件の候補にありません"),
        ));
    }
    Ok(Answer {
        choices: first
            .iter()
            .map(|c| {
                let id = c.instrument_id.as_str();
                let pick = if bought.contains_key(id) {
                    PickRecord::Buy
                } else {
                    PickRecord::Pass
                };
                (c.instrument_id.clone(), pick, reasons.get(id).cloned())
            })
            .collect(),
    })
}

/// Records the person's choices for `day`, which must be the day they are asked about now
/// (`PRACTICE_DAY_MISMATCH` otherwise: nothing is recorded). Each candidate is answered at
/// most once and no other instrument is (`PRACTICE_CHOICES_INVALID`).
///
/// The person may stop before the last candidate: the ones answered are the first of the
/// purchase order, and what they chose to buy must fill the free slots in the engine's own
/// allocation ([`expect`]). The candidates left are not asked (`HUMAN_UNASKED`, [`Record::unshown`]):
/// no pass is made up for them. A recorded day is not decided again.
pub fn decide(
    view: &View,
    data_root: &Path,
    practice_id: &str,
    day: Date,
    answer: &Answer,
    stamp: &Stamp,
) -> Result<(), PracticeError> {
    let store = PracticeStore::new(data_root);
    store.locked(|| {
        let question = current_question(&store, view, practice_id, day)?;
        let mut chosen: BTreeMap<&str, usize> = BTreeMap::new();
        for (k, (id, _, _)) in answer.choices.iter().enumerate() {
            if chosen.insert(id.as_str(), k).is_some() {
                return Err(error(
                    "PRACTICE_CHOICES_INVALID",
                    format!("{id} の選択が2つあります"),
                ));
            }
        }
        // The answers are the first candidates of the purchase order, without a gap.
        let mut answered = 0;
        let mut gap = false;
        for c in &question.candidates {
            if chosen.remove(c.instrument_id.as_str()).is_some() {
                if gap {
                    return Err(error(
                        "PRACTICE_CHOICES_INVALID",
                        "候補には購入順に先頭から答えます（途中を飛ばせません）",
                    ));
                }
                answered += 1;
            } else {
                gap = true;
            }
        }
        if let Some(extra) = chosen.keys().next() {
            return Err(error(
                "PRACTICE_CHOICES_INVALID",
                format!("{extra} はこの日の候補にありません"),
            ));
        }
        if answered == 0 {
            return Err(error(
                "PRACTICE_CHOICES_INVALID",
                "先頭の候補から1件以上答えます",
            ));
        }
        if answered < question.candidates.len() {
            let picks: Vec<(String, PickRecord)> = answer
                .choices
                .iter()
                .map(|(id, pick, _)| (id.clone(), *pick))
                .collect();
            if !expect_in(&store, view, practice_id, &question, &picks)?.filled {
                return Err(error(
                    "PRACTICE_CHOICES_INVALID",
                    "買う予定の件数が空き枠に届いていないので、残りの候補にも答えます",
                ));
            }
        }
        let record = Record::Decision {
            day: day.to_string(),
            stamp: stamp.clone(),
            cash: question.cash.to_string(),
            free_slots: question.free_slots,
            holdings: question.holdings,
            shown: question
                .candidates
                .iter()
                .map(|c| Shown {
                    instrument_id: c.instrument_id.clone(),
                    rank: c.rank,
                    lot_cost: c.lot_cost.map(|d| d.to_string()),
                })
                .collect(),
            choices: answer
                .choices
                .iter()
                .map(|(id, choice, reason)| ChoiceRecord {
                    instrument_id: id.clone(),
                    choice: *choice,
                    reason: reason.clone(),
                })
                .collect(),
        };
        store.append(practice_id, &record)
    })
}

/// The question the person is at now, which must be on `day`.
fn current_question(
    store: &PracticeStore,
    view: &View,
    practice_id: &str,
    day: Date,
) -> Result<Question, PracticeError> {
    let practice = store.get(practice_id)?;
    if practice.finished.is_some() {
        return Err(error("PRACTICE_FINISHED", "この練習は終了しています"));
    }
    match asked(store, view, &practice)?.0 {
        Progress::Question(question) if question.decision == day => Ok(question),
        Progress::Question(question) => Err(error(
            "PRACTICE_DAY_MISMATCH",
            format!("いま答える日は {} です", question.decision),
        )),
        Progress::Complete { .. } => Err(error(
            "PRACTICE_DAY_MISMATCH",
            "決める日はもうありません。練習を終了してください",
        )),
    }
}

/// Stands aside from the question's day `day` for `days` sessions (`None`: until the person
/// resumes). `day` must be the day they are asked about now.
pub fn stand_aside(
    view: &View,
    data_root: &Path,
    practice_id: &str,
    day: Date,
    days: Option<u32>,
    reason: Option<String>,
    stamp: &Stamp,
) -> Result<(), PracticeError> {
    if days == Some(0) {
        return Err(error(
            "PRACTICE_CHOICES_INVALID",
            "しばらく入らない日数は1以上です",
        ));
    }
    let store = PracticeStore::new(data_root);
    store.locked(|| {
        current_question(&store, view, practice_id, day)?;
        store.append(
            practice_id,
            &Record::StandAside {
                day: day.to_string(),
                stamp: stamp.clone(),
                days,
                reason,
            },
        )
    })
}

/// Ends a stand-aside open since before `day`: the person is asked again from `day` on.
/// `day` is a session of the practice with such a stand-aside before it.
pub fn resume(
    view: &View,
    data_root: &Path,
    practice_id: &str,
    day: Date,
    stamp: &Stamp,
) -> Result<(), PracticeError> {
    let store = PracticeStore::new(data_root);
    store.locked(|| {
        let practice = store.get(practice_id)?;
        if practice.finished.is_some() {
            return Err(error("PRACTICE_FINISHED", "この練習は終了しています"));
        }
        let definition = &practice.definition;
        let records = store.records(practice_id)?;
        let decisions = decisions_of(view, definition, &records)?;
        let covered = decisions
            .stand_aside
            .iter()
            .any(|&(from, to)| from < day && day <= to);
        let on_calendar =
            sessions(view, definition.from_day()?, definition.to_day()?).contains(&day);
        if !covered || !on_calendar {
            return Err(error(
                "PRACTICE_NOT_STANDING_ASIDE",
                "その日はしばらく入らない期間の中ではありません",
            ));
        }
        store.append(
            practice_id,
            &Record::Resume {
                day: day.to_string(),
                stamp: stamp.clone(),
            },
        )
    })
}

/// Ends the practice at `end_day` (its last day, or the day the person stopped at): the
/// Preview of the practice up to `end_day` becomes its result. Every decision up to
/// `end_day` must be made (`PRACTICE_UNDECIDED_DAY`); a practice is finished once.
pub fn finish(
    view: &View,
    data_root: &Path,
    practice_id: &str,
    end_day: Date,
    now: &str,
) -> Result<Summary, PracticeError> {
    let store = PracticeStore::new(data_root);
    store.locked(|| {
        let practice = store.get(practice_id)?;
        if practice.finished.is_some() {
            return Err(error("PRACTICE_FINISHED", "この練習は終了しています"));
        }
        let definition = &practice.definition;
        let (from, to) = (definition.from_day()?, definition.to_day()?);
        if end_day < from || end_day > to {
            return Err(error(
                "PRACTICE_CHOICES_INVALID",
                "終了日は練習の期間の中です",
            ));
        }
        let (run, scratch) = run(&store, view, &practice, end_day)?;
        let summary = match run.step {
            Step::Finished(summary) => *summary,
            Step::Question(question) => {
                let _ = fs::remove_dir_all(scratch);
                return Err(error(
                    "PRACTICE_UNDECIDED_DAY",
                    format!("{} がまだ決まっていません", question.decision),
                ));
            }
        };
        let area = store.area(practice_id);
        let _ = fs::remove_dir_all(&area);
        fs::rename(&scratch, &area).map_err(io_error("keep the area of a practice"))?;
        let finished = Finished {
            finished_at: now.to_owned(),
            end_day: end_day.to_string(),
        };
        let path = store.dir.join(practice_id).join(FINISHED);
        let bytes = serde_json::to_vec(&finished)
            .map_err(|e| error("PRACTICE_STORE_UNAVAILABLE", e.to_string()))?;
        File::create(&path)
            .and_then(|mut file| {
                file.write_all(&bytes)?;
                file.sync_all()
            })
            .map_err(io_error("write the end of a practice"))?;
        Ok(summary)
    })
}

/// The result of a finished practice, read again from its area (`PRACTICE_NOT_FINISHED`
/// for one still being decided).
pub fn result(data_root: &Path, practice_id: &str) -> Result<Summary, PracticeError> {
    let store = PracticeStore::new(data_root);
    let practice = store.get(practice_id)?;
    if practice.finished.is_none() {
        return Err(error(
            "PRACTICE_NOT_FINISHED",
            "この練習はまだ終了していません",
        ));
    }
    PreviewArea::open(&store.area(practice_id))
        .and_then(|area| area.summary())
        .map_err(io_error("read the result of a practice"))
}

/// A finished practice beside the same period run fully automatically (the Preview of the
/// practice's definition, period, cash, costs and Settings without the person's gate).
pub struct Comparison {
    pub auto: Summary,
    pub human_curve: Vec<EquityPoint>,
    pub auto_curve: Vec<EquityPoint>,
}

/// Runs the automatic Preview for the period of a finished practice (up to its end day) and
/// reads the equity curves of both worlds. Nothing is kept: the automatic run is made in a
/// scratch area that is removed.
pub fn comparison(
    view: &View,
    data_root: &Path,
    practice_id: &str,
) -> Result<Comparison, PracticeError> {
    let store = PracticeStore::new(data_root);
    // Under the lock only what is read from the store; the Preview runs after it is let go,
    // so that it does not hold up the other practices (a finished practice never changes).
    let (practice, end_day, human_curve) = store.locked(|| {
        let practice = store.get(practice_id)?;
        let Some(finished) = &practice.finished else {
            return Err(error(
                "PRACTICE_NOT_FINISHED",
                "この練習はまだ終了していません",
            ));
        };
        let end_day = Date::parse(&finished.end_day).ok_or_else(|| corrupt(practice_id))?;
        let human_curve = PreviewArea::open(&store.area(practice_id))
            .and_then(|area| area.equity_curve())
            .map_err(io_error("read the equity curve of a practice"))?;
        Ok((practice, end_day, human_curve))
    })?;
    let definition = &practice.definition;
    let parameters =
        parameter_values(&definition.parameters).ok_or_else(|| corrupt(practice_id))?;
    let named: Vec<(&str, ParamValue)> = parameters.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    let scratch = scratch_area(&store, practice_id, "auto");
    fs::create_dir_all(&scratch).map_err(io_error("create the area of a comparison"))?;
    let ran = crate::preview::preview(
        view,
        &definition.definition.definition(),
        &named,
        &definition.request(end_day)?,
        &scratch,
        |_| ControlFlow::Continue(()),
    );
    let curve = ran.as_ref().ok().map(|_| {
        PreviewArea::open(&scratch)
            .and_then(|area| area.equity_curve())
            .map_err(io_error("read the equity curve of a comparison"))
    });
    let _ = fs::remove_dir_all(&scratch);
    let auto = ran?;
    let auto_curve = curve.expect("a run that succeeded has a curve")?;
    Ok(Comparison {
        auto,
        human_curve,
        auto_curve,
    })
}

/// A scratch area of its own beside a practice's, for a run that is made outside the lock (two
/// runs of one practice at once do not share it).
fn scratch_area(store: &PracticeStore, practice_id: &str, what: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    store
        .area(practice_id)
        .with_extension(format!("{what}-{pid}-{n}"))
}

/// The size of the cash and of each position of the run that checks the answers: cash that
/// never runs out, a holding limit nobody reaches, and positions of the same size (a share of
/// the equity, as `instruments` does), so that each candidate bought is a trade of its own.
const CHECK_CASH: u64 = 1_000_000_000_000_000;
const CHECK_POSITIONS: u32 = 1_000_000;

/// What bought at the next open and held to the Strategy's exit became.
#[derive(Clone, PartialEq, Debug)]
pub enum Checked {
    /// Sold (the whole position) on `sell_day`; `ret` is the proceeds over the outlay, both
    /// after costs, minus 1.
    Closed {
        buy_day: String,
        sell_day: String,
        ret: f64,
    },
    /// Bought on `buy_day` and still held when the data ends.
    Open { buy_day: String },
    /// Already held from an earlier candidate of the same instrument on that day.
    HeldBefore,
    /// Not bought (no open the next day, or not a candidate in this run).
    NotBought,
}

/// One candidate the person was shown, and what it became.
#[derive(Clone, PartialEq, Debug)]
pub struct CheckedCandidate {
    pub day: String,
    pub instrument_id: String,
    pub rank: u32,
    pub choice: PickRecord,
    pub reason: Option<String>,
    pub checked: Checked,
}

#[derive(Clone, Debug)]
struct Trade {
    buy_day: String,
    sell_day: Option<String>,
    ret: Option<f64>,
    /// Of a trade still open: the shares held, what they cost and what sales gave so far.
    open: Option<(i64, f64, f64)>,
}

/// The trades of a run's fills, per instrument: from the first BUY while flat to the SELL that
/// leaves nothing. Share conversions move the quantity and pay their cash in lieu.
fn trades_of(
    fills: &[crate::area::FillRow],
    adjustments: &[crate::area::AdjustmentRow],
) -> BTreeMap<String, Vec<Trade>> {
    enum Event<'a> {
        Adjust(&'a crate::area::AdjustmentRow),
        Fill(&'a crate::area::FillRow),
    }
    let mut events: Vec<(&str, u8, &str, Event)> = Vec::new();
    for a in adjustments {
        events.push((&a.effective_time, 0, &a.instrument_id, Event::Adjust(a)));
    }
    for f in fills {
        events.push((&f.fill_time, 1, &f.instrument_id, Event::Fill(f)));
    }
    events.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    struct Open {
        quantity: i64,
        outlay: f64,
        proceeds: f64,
        buy_day: String,
    }
    let mut open: BTreeMap<String, Open> = BTreeMap::new();
    let mut out: BTreeMap<String, Vec<Trade>> = BTreeMap::new();
    for (time, _, id, event) in events {
        let day = time.get(..10).unwrap_or(time).to_owned();
        match event {
            Event::Fill(f) if f.quantity > 0 => {
                let held = open.entry(id.to_owned()).or_insert_with(|| Open {
                    quantity: 0,
                    outlay: 0.0,
                    proceeds: 0.0,
                    buy_day: day.clone(),
                });
                held.quantity += f.quantity;
                held.outlay += f.quantity as f64 * f.price + f.cost;
            }
            Event::Fill(f) => {
                let Some(held) = open.get_mut(id) else {
                    continue;
                };
                held.quantity += f.quantity;
                held.proceeds += (-f.quantity) as f64 * f.price - f.cost;
                if held.quantity <= 0 {
                    let held = open.remove(id).expect("the position is open");
                    out.entry(id.to_owned()).or_default().push(Trade {
                        buy_day: held.buy_day,
                        sell_day: Some(day),
                        ret: Some(held.proceeds / held.outlay - 1.0),
                        open: None,
                    });
                }
            }
            Event::Adjust(a) => {
                if let Some(held) = open.get_mut(id) {
                    held.quantity = a.quantity_after as i64;
                    held.proceeds += a.cash_in_lieu;
                }
            }
        }
    }
    for (id, held) in open {
        out.entry(id).or_default().push(Trade {
            buy_day: held.buy_day,
            sell_day: None,
            ret: None,
            open: Some((held.quantity, held.outlay, held.proceeds)),
        });
    }
    out
}

/// A run of the Preview that buys only the given candidates (see [`crate::practice::shadow_run`])
/// and the trades it made, with the last price of each instrument it still held.
struct ShadowTrades {
    trades: BTreeMap<String, Vec<Trade>>,
    prices: BTreeMap<String, f64>,
}

/// Runs the shadow Preview of `practice` over its first day to `to`, buying `buys` (per decision
/// day, instrument ids) with cash and positions that never run out. Made in a scratch area of
/// its own, removed afterwards; takes no lock.
fn run_shadow(
    store: &PracticeStore,
    view: &View,
    practice: &Practice,
    buys: &BTreeMap<Date, Vec<String>>,
    to: Date,
) -> Result<ShadowTrades, PracticeError> {
    let definition = &practice.definition;
    let practice_id = &definition.practice_id;
    let parameters =
        parameter_values(&definition.parameters).ok_or_else(|| corrupt(practice_id))?;
    let named: Vec<(&str, ParamValue)> = parameters.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    let neutral = definition.definition.definition();
    let mut request = definition.request(to)?;
    request.initial_cash = Decimal::from(CHECK_CASH);
    // A holding limit nobody reaches (the practice's own is not the check's).
    request.holding = Holding {
        max_positions: Some(CHECK_POSITIONS),
        position_budget: None,
        add_buy: None,
        reserve_ratio: None,
        account: request.holding.account,
    };
    let scratch = scratch_area(store, practice_id, "check");
    fs::create_dir_all(&scratch).map_err(io_error("create the area of a check"))?;
    let ran = crate::practice::shadow_run(view, &neutral, &named, &request, buys, &scratch);
    let read = ran.as_ref().ok().map(|_| {
        PreviewArea::open(&scratch)
            .and_then(|area| Ok((area.fills()?, area.share_adjustments()?, area.holdings()?)))
            .map_err(io_error("read the fills of a check"))
    });
    let _ = fs::remove_dir_all(&scratch);
    ran?;
    let (fills, adjustments, holdings) = read.expect("a run that succeeded has fills")?;
    // The holdings are in time order: the last row of an instrument is its latest price.
    let prices = holdings
        .into_iter()
        .map(|h| (h.instrument_id, h.price))
        .collect();
    Ok(ShadowTrades {
        trades: trades_of(&fills, &adjustments),
        prices,
    })
}

/// [`check_answers`]'s result: the candidates the person answered, and how many they were not
/// asked about (not answers, so neither bought nor passed).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct CheckedAnswers {
    pub candidates: Vec<CheckedCandidate>,
    pub unshown: usize,
}

/// What each candidate the person answered in a finished practice became if bought: every
/// answered candidate (bought or passed) is bought at the next open in one run of the Preview
/// whose cash and positions never run out, and held to the Strategy's own exit (docs/spec/
/// practice.md §6, level 2). The run goes on past the practice's end day to the end of the
/// data: this is the answer, read only once the practice is finished.
pub fn check_answers(
    view: &View,
    data_root: &Path,
    practice_id: &str,
) -> Result<CheckedAnswers, PracticeError> {
    let store = PracticeStore::new(data_root);
    // Under the lock only what is read from the store; the Preview runs after it is let go,
    // so that it does not hold up the other practices (a finished practice never changes).
    let (practice, shown, buys, unshown) = store.locked(|| {
        let practice = store.get(practice_id)?;
        let Some(finished) = &practice.finished else {
            return Err(error(
                "PRACTICE_NOT_FINISHED",
                "この練習はまだ終了していません",
            ));
        };
        let end_day = finished.end_day.clone();
        let mut shown: Vec<(Date, CheckedCandidate)> = Vec::new();
        let mut buys: BTreeMap<Date, Vec<String>> = BTreeMap::new();
        let mut unshown = 0;
        for record in store.records(practice_id)? {
            let Record::Decision {
                day,
                shown: offered,
                choices,
                ..
            } = &record
            else {
                continue;
            };
            if day.as_str() > end_day.as_str() {
                continue;
            }
            // The candidates not asked about are not answers: not checked, and not passes.
            unshown += record.unshown().len();
            let date = Date::parse(day).ok_or_else(|| corrupt(practice_id))?;
            for s in offered {
                let Some(choice) = choices.iter().find(|c| c.instrument_id == s.instrument_id)
                else {
                    continue;
                };
                buys.entry(date).or_default().push(s.instrument_id.clone());
                shown.push((
                    date,
                    CheckedCandidate {
                        day: day.clone(),
                        instrument_id: s.instrument_id.clone(),
                        rank: s.rank,
                        choice: choice.choice,
                        reason: choice.reason.clone(),
                        checked: Checked::NotBought,
                    },
                ));
            }
        }
        Ok((practice, shown, buys, unshown))
    })?;
    if shown.is_empty() {
        return Ok(CheckedAnswers {
            candidates: Vec::new(),
            unshown,
        });
    }
    let from = practice.definition.from_day()?;
    let calendar = sessions(view, from, Date(i32::MAX));
    let Some(&last) = calendar.last() else {
        return Ok(CheckedAnswers {
            candidates: Vec::new(),
            unshown,
        });
    };
    let trades = run_shadow(&store, view, &practice, &buys, last)?.trades;
    let mut out = Vec::with_capacity(shown.len());
    for (date, mut candidate) in shown {
        let next = calendar.iter().find(|d| **d > date).map(|d| d.to_string());
        let mine = trades.get(&candidate.instrument_id);
        candidate.checked = match (next, mine) {
            (Some(next), Some(list)) => {
                if let Some(t) = list.iter().find(|t| t.buy_day == next) {
                    match (&t.sell_day, t.ret) {
                        (Some(sell_day), Some(ret)) => Checked::Closed {
                            buy_day: t.buy_day.clone(),
                            sell_day: sell_day.clone(),
                            ret,
                        },
                        _ => Checked::Open {
                            buy_day: t.buy_day.clone(),
                        },
                    }
                } else if list
                    .iter()
                    .any(|t| t.buy_day < next && t.sell_day.as_ref().is_none_or(|s| *s >= next))
                {
                    Checked::HeldBefore
                } else {
                    Checked::NotBought
                }
            }
            _ => Checked::NotBought,
        };
        out.push(candidate);
    }
    Ok(CheckedAnswers {
        candidates: out,
        unshown,
    })
}

/// The most shadow holdings a question shows (docs/spec/practice.md §5).
pub const SHADOW_MAX: usize = 10;

/// What a passed candidate has become by the day of the question.
#[derive(Clone, PartialEq, Debug)]
pub enum ShadowState {
    /// Still held on the day: the return at that day's close against the outlay (the sales so
    /// far counted), before the costs of selling the rest; none when the close is unknown.
    Open { ret: Option<f64> },
    /// Sold by the Strategy's exit, filled on `sell_day` (on or before the day).
    Closed { sell_day: String, ret: f64 },
}

/// A candidate the person passed over, followed as if bought at the next open.
#[derive(Clone, PartialEq, Debug)]
pub struct ShadowHolding {
    pub instrument_id: String,
    pub rank: u32,
    pub passed_day: String,
    pub buy_day: String,
    pub state: ShadowState,
}

/// The passed candidates followed up to a question's day.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Shadow {
    /// The latest passed ones, at most [`SHADOW_MAX`], the day passed descending.
    pub holdings: Vec<ShadowHolding>,
    /// The older ones left out because of the limit.
    pub truncated: usize,
}

/// The passed candidates of the practice's recorded days, followed to `day` (the question's
/// day: nothing after it is read). The same run as the answers' (one Preview with cash and
/// positions that never run out), so they are a close approximation of an account that bought
/// them, not an account: the sum of them is not the account's.
pub fn shadow_holdings(
    view: &View,
    data_root: &Path,
    practice_id: &str,
    day: Date,
) -> Result<Shadow, PracticeError> {
    let store = PracticeStore::new(data_root);
    let (practice, passed) = store.locked(|| {
        let practice = store.get(practice_id)?;
        let mut passed: Vec<(Date, String, u32)> = Vec::new();
        for record in store.records(practice_id)? {
            let Record::Decision {
                day: decided,
                shown,
                choices,
                ..
            } = record
            else {
                continue;
            };
            let date = Date::parse(&decided).ok_or_else(|| corrupt(practice_id))?;
            if date >= day {
                continue;
            }
            for c in choices.iter().filter(|c| c.choice == PickRecord::Pass) {
                let rank = shown
                    .iter()
                    .find(|s| s.instrument_id == c.instrument_id)
                    .map_or(0, |s| s.rank);
                passed.push((date, c.instrument_id.clone(), rank));
            }
        }
        Ok((practice, passed))
    })?;
    if passed.is_empty() {
        return Ok(Shadow::default());
    }
    let mut buys: BTreeMap<Date, Vec<String>> = BTreeMap::new();
    for (date, id, _) in &passed {
        buys.entry(*date).or_default().push(id.clone());
    }
    let from = practice.definition.from_day()?;
    let calendar = sessions(view, from, day);
    let run = run_shadow(&store, view, &practice, &buys, day)?;
    let mut holdings = Vec::new();
    for (date, id, rank) in passed {
        let Some(next) = calendar.iter().find(|d| **d > date).map(|d| d.to_string()) else {
            continue;
        };
        let Some(trade) = run
            .trades
            .get(&id)
            .and_then(|list| list.iter().find(|t| t.buy_day == next))
        else {
            continue;
        };
        let state = match (&trade.sell_day, trade.ret) {
            (Some(sell_day), Some(ret)) => ShadowState::Closed {
                sell_day: sell_day.clone(),
                ret,
            },
            _ => ShadowState::Open {
                ret: trade.open.and_then(|(quantity, outlay, proceeds)| {
                    let price = *run.prices.get(&id)?;
                    Some((proceeds + quantity as f64 * price) / outlay - 1.0)
                }),
            },
        };
        holdings.push(ShadowHolding {
            instrument_id: id,
            rank,
            passed_day: date.to_string(),
            buy_day: next,
            state,
        });
    }
    // The latest passed first; the oldest are left out beyond the limit.
    holdings.sort_by(|a, b| b.passed_day.cmp(&a.passed_day).then(a.rank.cmp(&b.rank)));
    let truncated = holdings.len().saturating_sub(SHADOW_MAX);
    holdings.truncate(SHADOW_MAX);
    Ok(Shadow {
        holdings,
        truncated,
    })
}

/// The shadow holdings at the day the person is asked about now (none when every day is
/// decided): kept with the ask, so the screen asking for them after the question does not
/// run what the question already did.
pub fn shadow_now(
    view: &View,
    data_root: &Path,
    practice_id: &str,
) -> Result<Option<(Date, Shadow)>, PracticeError> {
    let store = PracticeStore::new(data_root);
    let practice = store.get(practice_id)?;
    if practice.finished.is_some() {
        return Err(error("PRACTICE_FINISHED", "この練習は終了しています"));
    }
    let Progress::Question(question) = asked(&store, view, &practice)?.0 else {
        return Ok(None);
    };
    let key = asked_key(&store, practice_id);
    let (records, number) = (records_len(&store, practice_id), view.number());
    {
        let cache = ASKED.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(a) = cache.get(&key)
            && a.records == records
            && a.view == number
            && let Some(shadow) = &a.shadow
        {
            return Ok(Some((question.decision, shadow.clone())));
        }
    }
    let shadow = shadow_holdings(view, data_root, practice_id, question.decision)?;
    let mut cache = ASKED.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(a) = cache.get_mut(&key)
        && a.records == records
        && a.view == number
    {
        a.shadow = Some(shadow.clone());
    }
    Ok(Some((question.decision, shadow)))
}

/// How many sessions of closes a question shows before its day.
pub const CHART_SESSIONS: usize = 120;

/// What a screen shows beside a question: the closes of its candidates up to the day asked
/// about (the day included, nothing after), and the session before that day when it is not
/// before the practice's first day.
#[derive(Clone, PartialEq, Debug)]
pub struct QuestionContext {
    pub previous_day: Option<Date>,
    /// The sessions shown (the last [`CHART_SESSIONS`] up to `day`).
    pub days: Vec<Date>,
    /// Per candidate, the close on each of `days` (`None` without a bar that day).
    pub closes: BTreeMap<String, Vec<Option<f64>>>,
    /// Per candidate, the split-adjusted open, high, low and close on each of `days` (`None`
    /// without a bar that day): the candles of the chart.
    pub bars: BTreeMap<String, Vec<Option<[f64; 4]>>>,
    /// Per candidate, the split-adjusted volume (shares, `adj_volume`) on each of `days`: `None`
    /// without a bar that day or with a bar whose volume is unknown, never 0 in its place.
    pub volumes: BTreeMap<String, Vec<Option<f64>>>,
    /// Per candidate, the look of its recent moves ([`Shape`]); `None` when it cannot be
    /// told (too short a history, or no stop width).
    pub shapes: BTreeMap<String, Option<Shape>>,
}

/// The bar sizes of a [`Shape`], in sessions: a day, a week, about a month.
pub const SHAPE_FRAMES: [usize; 3] = [1, 5, 20];
/// How many bars of each size a [`Shape`] holds.
pub const SHAPE_BARS: usize = 3;
/// The stop width is measured against the lowest low of this many sessions.
const SHAPE_STOP_SESSIONS: usize = 10;
/// How many sessions of history the shape reads (the longest bars need 61 closes; the rest
/// is slack for days without a bar).
const SHAPE_LOOKBACK: usize = 130;

/// The look of a candidate's recent moves at the question's day D, from prices up to D only
/// (docs/spec/practice.md §5.3). For the bar sizes of [`SHAPE_FRAMES`], the last
/// [`SHAPE_BARS`] bars (not overlapping, split-adjusted, counted over the instrument's own
/// sessions) are rounded by the stop width `W`: the adjusted close at D over the lowest
/// adjusted low of the last ten sessions, minus 1 (how far a close below the ten-day low
/// exit is). A bar's level is its sign times 0 for under a quarter of the width, 1 under half,
/// 2 under the width, 3 from the width on, where the width of a bar of `n` sessions is
/// `W` times the square root of `n` (a longer bar moves more, and with the same `W` most
/// month bars would sit at the ends).
#[derive(Clone, PartialEq, Debug)]
pub struct Shape {
    pub stop_width: f64,
    /// Per bar size, the levels (-3..=3) of the bars, oldest first.
    pub levels: [[i8; SHAPE_BARS]; 3],
    /// Per bar size, the bars' returns (a ratio), oldest first.
    pub returns: [[f64; SHAPE_BARS]; 3],
}

fn shape_level(ret: f64, width: f64) -> i8 {
    let size = ret.abs();
    let steps = if size >= width {
        3
    } else if size >= 0.5 * width {
        2
    } else if size >= 0.25 * width {
        1
    } else {
        0
    };
    if ret < 0.0 { -steps } else { steps }
}

/// The [`Shape`] of an instrument from its adjusted closes and lows up to D (oldest first,
/// one per session with a bar; D is the last). `None` without 61 closes and ten lows, with
/// a price that is not positive, or when the stop width is not above zero (a close at the
/// ten-day low would put every bar in the biggest level).
pub fn shape_of(closes: &[f64], lows: &[f64]) -> Option<Shape> {
    let n = closes.len();
    let longest = SHAPE_FRAMES[2] * SHAPE_BARS;
    if n <= longest || lows.len() != n {
        return None;
    }
    let price = |v: f64| v.is_finite() && v > 0.0;
    if !closes[n - 1 - longest..].iter().all(|&c| price(c))
        || !lows[n - SHAPE_STOP_SESSIONS..].iter().all(|&l| price(l))
    {
        return None;
    }
    let lowest = lows[n - SHAPE_STOP_SESSIONS..]
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min);
    let width = closes[n - 1] / lowest - 1.0;
    if width.is_nan() || width <= 0.0 {
        return None;
    }
    let mut levels = [[0i8; SHAPE_BARS]; 3];
    let mut returns = [[0.0f64; SHAPE_BARS]; 3];
    for (f, &frame) in SHAPE_FRAMES.iter().enumerate() {
        let frame_width = width * (frame as f64).sqrt();
        for k in 0..SHAPE_BARS {
            let ret = closes[n - 1 - frame * k] / closes[n - 1 - frame * (k + 1)] - 1.0;
            // Oldest first: the bar `k` back is placed from the right.
            levels[f][SHAPE_BARS - 1 - k] = shape_level(ret, frame_width);
            returns[f][SHAPE_BARS - 1 - k] = ret;
        }
    }
    Some(Shape {
        stop_width: width,
        levels,
        returns,
    })
}

/// The adjusted closes and lows of `id` up to `day` (the last session with a bar must be
/// `day`), as the DSL's `adj_close` and `adj_low` read them.
fn adjusted_history(view: &View, from: Date, day: Date, id: &str) -> Option<(Vec<f64>, Vec<f64>)> {
    let prices = view.daily_market(&[id], from, day).to_vecs();
    let factors = view.daily_adjustment(&[id], Date(i32::MIN), day).to_vecs();
    let (prices, factors) = (prices.first()?, factors.first()?);
    let cumulative = CumulativeFactors::new(prices, factors);
    let (mut closes, mut lows) = (Vec::new(), Vec::new());
    let mut last = None;
    let mut row = 0;
    for chunk in prices {
        let bars = BarColumns::new(chunk);
        for (i, &session) in bars.session_dates.iter().enumerate() {
            if session <= day.0 {
                closes.push(cumulative.adjust_price(row, bars.close[i]));
                lows.push(cumulative.adjust_price(row, bars.low[i]));
                last = Some(session);
            }
            row += 1;
        }
    }
    (last == Some(day.0)).then_some((closes, lows))
}

/// The adjusted open, high, low and close of `id` on each of `days` (ascending), as the DSL's
/// `adj_*` read them at the last of them, and its adjusted volume (`adj_volume`, in shares);
/// `None` for a day without a bar, and for a volume the bar does not have (not 0).
fn adjusted_bars(
    view: &View,
    days: &[Date],
    id: &str,
) -> (Vec<Option<[f64; 4]>>, Vec<Option<f64>>) {
    let (Some(&first), Some(&last)) = (days.first(), days.last()) else {
        return (Vec::new(), Vec::new());
    };
    let prices = view.daily_market(&[id], first, last).to_vecs();
    let factors = view.daily_adjustment(&[id], Date(i32::MIN), last).to_vecs();
    let mut by_day: BTreeMap<i32, [f64; 4]> = BTreeMap::new();
    let mut volume_by_day: BTreeMap<i32, f64> = BTreeMap::new();
    if let (Some(prices), Some(factors)) = (prices.first(), factors.first()) {
        let cumulative = CumulativeFactors::new(prices, factors);
        let mut row = 0;
        for chunk in prices {
            let bars = BarColumns::new(chunk);
            for (i, &session) in bars.session_dates.iter().enumerate() {
                let adjust = |price: f64| cumulative.adjust_price(row, price);
                by_day.insert(
                    session,
                    [
                        adjust(bars.open[i]),
                        adjust(bars.high[i]),
                        adjust(bars.low[i]),
                        adjust(bars.close[i]),
                    ],
                );
                if let Some(volume) = bars.volume.get(i).filter(|v| v.is_finite()) {
                    volume_by_day.insert(session, cumulative.adjust_volume(row, volume));
                }
                row += 1;
            }
        }
    }
    (
        days.iter().map(|d| by_day.get(&d.0).copied()).collect(),
        days.iter()
            .map(|d| volume_by_day.get(&d.0).copied())
            .collect(),
    )
}

/// The context of the question on `day`: the closes of `instrument_ids` from the
/// [`CHART_SESSIONS`] sessions up to `day`.
pub fn question_context(
    view: &View,
    from: Date,
    day: Date,
    instrument_ids: &[String],
) -> QuestionContext {
    let all = sessions(view, Date(i32::MIN), day);
    let previous_day = all
        .len()
        .checked_sub(2)
        .map(|k| all[k])
        .filter(|&d| d >= from);
    let days: Vec<Date> = all[all.len().saturating_sub(CHART_SESSIONS)..].to_vec();
    let mut closes = BTreeMap::new();
    let mut bars = BTreeMap::new();
    let mut volumes = BTreeMap::new();
    for id in instrument_ids {
        let (candles, shares) = adjusted_bars(view, &days, id);
        bars.insert(id.clone(), candles);
        volumes.insert(id.clone(), shares);
    }
    if let (Some(&first), Some(&last)) = (days.first(), days.last()) {
        for id in instrument_ids {
            let mut by_day: BTreeMap<i32, f64> = BTreeMap::new();
            for chunks in view.daily_market(&[id.as_str()], first, last).to_vecs() {
                for chunk in &chunks {
                    let (dates, close) = qrp_data::BarColumns::closes(chunk);
                    by_day.extend(dates.iter().copied().zip(close.iter().copied()));
                }
            }
            closes.insert(
                id.clone(),
                days.iter().map(|d| by_day.get(&d.0).copied()).collect(),
            );
        }
    }
    let from = all[all.len().saturating_sub(SHAPE_LOOKBACK)..]
        .first()
        .copied()
        .unwrap_or(day);
    let shapes = instrument_ids
        .iter()
        .map(|id| {
            let shape = adjusted_history(view, from, day, id)
                .and_then(|(closes, lows)| shape_of(&closes, &lows));
            (id.clone(), shape)
        })
        .collect();
    QuestionContext {
        previous_day,
        days,
        closes,
        bars,
        volumes,
        shapes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::area::{AdjustmentRow, FillRow};

    fn fill(id: &str, time: &str, quantity: i64, price: f64, cost: f64) -> FillRow {
        FillRow {
            order_id: 0,
            instrument_id: id.to_owned(),
            fill_time: time.to_owned(),
            quantity,
            price,
            cost,
            tax: 0.0,
            interest: 0.0,
            lot: 0,
        }
    }

    /// 61 closes of 100 with the last one `last`, and lows of 100 except the last ten (`low`).
    fn flat_history(last: f64, low: f64) -> (Vec<f64>, Vec<f64>) {
        let mut closes = vec![100.0; 61];
        closes[60] = last;
        let mut lows = vec![100.0; 61];
        for l in &mut lows[51..] {
            *l = low;
        }
        (closes, lows)
    }

    #[test]
    fn a_shape_rounds_each_bar_by_the_stop_width() {
        // Close 101 over a ten-day low of 99: W = 101/99 - 1 = 2.02%. A move of +1% is 0.495 W,
        // under 0.5 W, so a day's bar is level 1. The same move is 0.22 of the week's width
        // (W times root 5) and 0.11 of the month's (W times root 20): level 0. The bars before
        // it did not move.
        let (closes, lows) = flat_history(101.0, 99.0);
        let shape = shape_of(&closes, &lows).unwrap();
        assert!((shape.stop_width - (101.0 / 99.0 - 1.0)).abs() < 1e-12);
        assert_eq!(shape.levels, [[0, 0, 1], [0, 0, 0], [0, 0, 0]]);
        assert!((shape.returns[2][2] - 0.01).abs() < 1e-12);
        assert_eq!(shape.returns[1][0], 0.0);
        // A fall of 5% against W = 95/94 - 1 = 1.06% is far past W: -3.
        let (mut closes, lows) = flat_history(95.0, 94.0);
        closes[59] = 100.0;
        let shape = shape_of(&closes, &lows).unwrap();
        assert_eq!(shape.levels[0], [0, 0, -3]);
        // The boundaries: exactly 0.25 W is level 1, 0.5 W level 2, W level 3.
        assert_eq!(shape_level(0.25, 1.0), 1);
        assert_eq!(shape_level(0.2499, 1.0), 0);
        assert_eq!(shape_level(-0.5, 1.0), -2);
        assert_eq!(shape_level(1.0, 1.0), 3);
        assert_eq!(shape_level(-4.0, 1.0), -3);
    }

    #[test]
    fn the_bars_are_counted_back_from_the_day_without_overlap() {
        // A 20-session bar falls: the closes step down every 20 sessions from the start.
        let mut closes = vec![100.0; 61];
        for (k, c) in closes.iter_mut().enumerate() {
            *c = 100.0 - (k / 20) as f64 * 20.0;
        }
        // Closes: 100 for 0..20, 80 for 20..40, 60 for 40..60, 40 at 60.
        let lows = vec![35.0; 61];
        let shape = shape_of(&closes, &lows).unwrap();
        // W = 40/35 - 1 = 14.3%, the month's width W times root 20 = 63.9%. The month bars look
        // at indices 60/40, 40/20 and 20/0 and fall 33.3%, 25% and 20%: 0.52, 0.39 and 0.31 of
        // the width, so levels -2, -1 and -1 (oldest first: -1, -1, -2).
        assert!((shape.returns[2][2] - (40.0 / 60.0 - 1.0)).abs() < 1e-12);
        assert!((shape.returns[2][1] - (60.0 / 80.0 - 1.0)).abs() < 1e-12);
        assert!((shape.returns[2][0] - (80.0 / 100.0 - 1.0)).abs() < 1e-12);
        assert_eq!(shape.levels[2], [-1, -1, -2]);
        // The week's bars cover only the last 15 sessions, all at 40 or 60 or 80: the last one
        // is 40/60 -33% over a width of 14.3% * root 5 = 31.9%: level -3.
        assert_eq!(shape.levels[1][2], -3);
    }

    #[test]
    fn a_shape_is_unknown_without_the_history_or_a_stop_width() {
        let (closes, lows) = flat_history(101.0, 99.0);
        // 60 closes are one short.
        assert!(shape_of(&closes[1..], &lows[1..]).is_none());
        // The close at the ten-day low: no stop width.
        let (closes, lows) = flat_history(99.0, 99.0);
        assert!(shape_of(&closes, &lows).is_none());
        // A close that is not a price.
        let (mut closes, lows) = flat_history(101.0, 99.0);
        closes[10] = 0.0;
        assert!(shape_of(&closes, &lows).is_none());
        let (mut closes, lows) = flat_history(101.0, 99.0);
        closes[0] = f64::NAN;
        assert!(shape_of(&closes, &lows).is_none());
    }

    #[test]
    fn a_trade_runs_from_the_first_buy_to_the_sell_that_leaves_nothing() {
        let fills = vec![
            fill("A", "2025-01-06T09:00:00+09:00", 100, 1000.0, 10.0),
            fill("A", "2025-01-10T09:00:00+09:00", -150, 600.0, 10.0),
            fill("A", "2025-01-14T09:00:00+09:00", -50, 700.0, 10.0),
            fill("B", "2025-01-07T09:00:00+09:00", 100, 500.0, 0.0),
        ];
        // A 2-for-1 split on the 8th: 100 shares become 200, and a fraction paid in cash.
        let adjustments = vec![AdjustmentRow {
            instrument_id: "A".to_owned(),
            effective_time: "2025-01-08T00:00:00+09:00".to_owned(),
            factor: 2.0,
            quantity_before: 100,
            quantity_after: 200,
            fraction: 0.0,
            cash_in_lieu: 0.0,
            tax: 0.0,
        }];
        let trades = trades_of(&fills, &adjustments);
        let a = &trades["A"];
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].buy_day, "2025-01-06");
        assert_eq!(a[0].sell_day.as_deref(), Some("2025-01-14"));
        // Outlay 100*1000+10; proceeds 150*600-10 + 50*700-10.
        let expected = (150.0 * 600.0 - 10.0 + 50.0 * 700.0 - 10.0) / (100.0 * 1000.0 + 10.0) - 1.0;
        assert!((a[0].ret.unwrap() - expected).abs() < 1e-12);
        // B was never sold.
        let b = &trades["B"];
        assert_eq!((b[0].sell_day.as_ref(), b[0].ret), (None, None));
    }

    #[test]
    fn a_position_bought_again_after_it_was_sold_is_a_second_trade() {
        let fills = vec![
            fill("A", "2025-01-06T09:00:00+09:00", 100, 100.0, 0.0),
            fill("A", "2025-01-07T09:00:00+09:00", -100, 110.0, 0.0),
            fill("A", "2025-01-08T09:00:00+09:00", 100, 100.0, 0.0),
            fill("A", "2025-01-09T09:00:00+09:00", -100, 90.0, 0.0),
        ];
        let trades = trades_of(&fills, &[]);
        let a = &trades["A"];
        assert_eq!(a.len(), 2);
        assert!((a[0].ret.unwrap() - 0.1).abs() < 1e-12);
        assert!((a[1].ret.unwrap() + 0.1).abs() < 1e-12);
    }
}
