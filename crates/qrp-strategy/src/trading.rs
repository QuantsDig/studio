//! Paper Trading (docs/spec/trading.md): a saved Strategy version run from its start day to
//! the Data Plane's last day. Each advance is the Preview of that period (the same
//! `preview`, so the result is bit for bit the backtest of the same conditions); it keeps
//! the Preview's area as the Trading's latest result and appends one line to the
//! Trading's journal for each new session up to the last day (sessions an advance missed
//! are caught up, one line each): the cash, equity, holdings, the day's fills and the
//! orders for the next open. The journal is the forward record and is never rewritten;
//! when a later run no longer reproduces a recorded day (a re-received day, another build),
//! the new line says so.
//!
//! `tradings/t<n>/1.json` holds the definition (written once, through
//! [`qrp_data::versions`]), `tradings/t<n>/stopped` the time it was stopped, and
//! `tradings/t<n>/journal.ndjson` and `tradings/t<n>/area/` what the advances made;
//! `tradings/advance.lock` (`flock`) keeps advances one at a time across processes.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use qrp_data::versions::{StoreError, VersionStore};
use qrp_data::{Date, View};
use qrp_dsl::ParamValue;
use qrp_engine::{Costs, Decimal, Moment};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::area::{FillRow, OpenHolding, OpenOrder, PreviewArea, Summary};
use crate::definition::Definition;
use crate::ndjson;
use crate::preview::declared_values;
use crate::preview::{PreviewError, PreviewRequest, PreviewVersion, preview_versions, sessions};
use crate::providers::Provider;
use crate::run_params::{
    SLOTS_COPIED_FILE, SettingsRecord, SlotsCopy, limit_of_versions, parameter_values,
};
use crate::store::StrategyStore;

/// One Trading as created (never changed afterwards).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct TradingDefinition {
    pub trading_id: String,
    pub strategy_id: String,
    pub version: u32,
    /// Every declared parameter's value, as the Preview request takes them.
    pub parameters: Map<String, Value>,
    /// The first observation day (`YYYY-MM-DD`).
    pub from: String,
    /// Yen, as a decimal string.
    pub initial_cash: String,
    /// The commission rate of [`Provider::Rate`]; 0 for the other providers.
    pub commission_rate: f64,
    pub slippage_bps: f64,
    /// The broker's commission table (costs.md §3). A Trading created before the provider
    /// was chosen has none: it reads as `RATE`, its results unchanged.
    #[serde(default)]
    pub provider: Provider,
    /// The Settings when it was created: the candidates' budget rule does not follow later
    /// changes of the Settings.
    pub settings: SettingsRecord,
    /// UTC, RFC 3339.
    pub created_at: String,
}

impl TradingDefinition {
    pub fn from_day(&self) -> Result<Date, TradingError> {
        Date::parse(&self.from).ok_or_else(|| corrupt(&self.trading_id))
    }

    /// The Preview request of the period `from..=to`.
    pub fn request(&self, to: Date) -> Result<PreviewRequest, TradingError> {
        Ok(PreviewRequest {
            holding: self.settings.holding(),
            from: self.from_day()?,
            to,
            initial_cash: self
                .initial_cash
                .parse::<Decimal>()
                .map_err(|_| corrupt(&self.trading_id))?,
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

/// A Trading and whether it was stopped.
#[derive(Clone, PartialEq, Debug)]
pub struct Trading {
    pub definition: TradingDefinition,
    /// UTC, RFC 3339; a stopped Trading is not advanced any more.
    pub stopped_at: Option<String>,
}

/// One line of the journal: what an advance found for a new last day.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct JournalEntry {
    /// The observation day S (`YYYY-MM-DD`).
    pub day: String,
    /// When it was recorded (UTC, RFC 3339), with the build and the Data Plane view.
    pub recorded_at: String,
    pub build_id: String,
    pub view: u64,
    pub cash: f64,
    pub equity: f64,
    pub holdings: Vec<OpenHolding>,
    /// The fills at the open of S.
    pub fills: Vec<FillRow>,
    /// The orders for the next open.
    pub next_orders: Vec<OpenOrder>,
    /// The first earlier line that this run no longer reproduces.
    pub restated: Option<Restated>,
    /// What the Strategy's series a provider declared (`import alt`) held in the view of this
    /// advance (`data_series` of a QQL result, 旧番号 1820): the series' rows, last receipt and
    /// fingerprint, so that a later `restated` can be told to come from rows added to a series.
    /// None for a Strategy that reads no such series, and for a line written before it was
    /// kept; an earlier build reads the line and leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_series: Option<serde_json::Value>,
}

/// A recorded day whose valuation the run gives differently.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Restated {
    pub day: String,
    pub recorded_equity: f64,
    pub recorded_cash: f64,
    /// The run's valuation of that day (none when it values no such day).
    pub equity: Option<f64>,
    pub cash: Option<f64>,
    /// Whether the holdings (instrument and shares) differ.
    pub holdings_differ: bool,
}

/// What one advance did.
#[derive(Clone, PartialEq, Debug)]
pub struct Advance {
    pub trading_id: String,
    /// `RECORDED` (new days were appended: `recorded` lines, the last one `day`),
    /// `UP_TO_DATE` (the last day was recorded; the latest
    /// result is refreshed), `WAITING` (the start day is after the Data Plane's last day)
    /// or `STOPPED`.
    pub outcome: &'static str,
    pub day: Option<Date>,
    pub recorded: usize,
    pub restated: Option<Restated>,
    /// The days this advance turned into days that submit no BUY, to go on past a stop of
    /// their decision ([`Degrader`]); none for a Trading.
    pub degraded: Vec<Date>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct TradingError {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for TradingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for TradingError {}

impl From<PreviewError> for TradingError {
    fn from(error: PreviewError) -> TradingError {
        TradingError {
            code: error.code,
            message: error.message,
        }
    }
}

/// The code of an advance that stopped on a panic of its day loop (a fault of the program, not
/// of the data or the Strategy): the advance ends like any other stop, with this code.
pub const ADVANCE_INTERNAL: &str = "ADVANCE_INTERNAL";

/// The stop of a day loop that panicked: kept as the stop of the advance (an operation's
/// `status.json`, the screen's notice, the morning report), with the panic's own words.
/// The words of a panic's payload.
pub(crate) fn panic_words(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("理由は読めません")
}

fn internal_stop(payload: Box<dyn std::any::Any + Send>) -> PreviewError {
    let what = panic_words(payload.as_ref());
    PreviewError::new(
        ADVANCE_INTERNAL,
        format!("日の処理が内部エラーで止まりました（{what}）。Serviceのログを見てください"),
    )
}

/// Where [`inject_panic`] makes an advance panic: inside the day loop (the advance stops with
/// [`ADVANCE_INTERNAL`]), or before the advance begins (only the caller's own guard catches it).
#[doc(hidden)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PanicAt {
    DayLoop,
    BeforeAdvance,
    /// While the proposals of the night are written (a bound operation).
    ProposeOrders,
}

static INJECTED: std::sync::Mutex<Vec<(PathBuf, String, PanicAt)>> =
    std::sync::Mutex::new(Vec::new());

/// Makes the advances of Trading or operation `id` under `data_root` panic at `at` (`on`) or
/// not (`!on`). Only for the tests of the guards around an advance: no other panic of the day
/// loop can be had on demand. Nothing in the program calls it.
#[doc(hidden)]
pub fn inject_panic(data_root: &Path, id: &str, at: PanicAt, on: bool) {
    let mut injected = INJECTED.lock().unwrap_or_else(|e| e.into_inner());
    injected.retain(|(root, name, place)| !(root == data_root && name == id && *place == at));
    if on {
        injected.push((data_root.to_path_buf(), id.to_owned(), at));
    }
}

pub(crate) fn panic_if_injected(data_root: &Path, id: &str, at: PanicAt) {
    let hit = INJECTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|(root, name, place)| root == data_root && name == id && *place == at);
    if hit {
        panic!("injected panic of {id} at {at:?}");
    }
}

fn store_error(error: StoreError) -> TradingError {
    match error {
        StoreError::NotFound => TradingError {
            code: "TRADING_NOT_FOUND",
            message: "指定したTradingはありません".into(),
        },
        other => TradingError {
            code: "TRADING_STORE_UNAVAILABLE",
            message: other.to_string(),
        },
    }
}

fn io_error(what: &str) -> impl FnOnce(io::Error) -> TradingError + '_ {
    move |error| TradingError {
        code: "TRADING_STORE_UNAVAILABLE",
        message: format!("{what}: {error}"),
    }
}

fn corrupt(trading_id: &str) -> TradingError {
    TradingError {
        code: "TRADING_STORE_UNAVAILABLE",
        message: format!("{trading_id} の定義を読めません"),
    }
}

const JOURNAL: &str = "journal.ndjson";
const STOPPED: &str = "stopped";
const DELETED: &str = "deleted";
const AREA: &str = "area";
const LOCK: &str = "advance.lock";

/// The files a run (a Trading, an operation) keeps under its directory `<kind dir>/<id>/`:
/// the journal and the area of the latest advance. Shared by [`TradingStore`] and the
/// operations' store, so that one `advance` serves both.
#[derive(Clone, Debug)]
pub(crate) struct RunFiles {
    /// `tradings/` or `operations/`.
    pub(crate) dir: PathBuf,
}

impl RunFiles {
    pub(crate) fn journal(&self, id: &str) -> Result<Vec<JournalEntry>, TradingError> {
        ndjson::read(&self.dir.join(id).join(JOURNAL)).map_err(|error| match error {
            ndjson::ReadError::Io(error) => io_error("read the journal")(error),
            ndjson::ReadError::Corrupt => corrupt(id),
        })
    }

    pub(crate) fn append(&self, id: &str, entry: &JournalEntry) -> Result<(), TradingError> {
        ndjson::append(&self.dir.join(id).join(JOURNAL), entry)
            .map_err(io_error("write the journal"))
    }

    pub(crate) fn area(&self, id: &str) -> PathBuf {
        self.dir.join(id).join(AREA)
    }

    pub(crate) fn restated_now(&self, id: &str) -> Option<Restated> {
        let journal = self.journal(id).ok()?;
        let area = PreviewArea::open(&self.area(id)).ok()?;
        restatement(&journal, &area).ok().flatten()
    }
}

/// What an operation's advance keeps besides the journal: the days on which a stop of the
/// decision turned the day into one that submits no BUY (the days are the run's input from
/// then on: the same list gives a daily run and a run of the whole period the same result),
/// and the state of the latest advance.
pub(crate) trait Degrader {
    /// The days recorded so far, in any order.
    fn days(&self) -> Result<Vec<Date>, TradingError>;
    /// Records `day` as one that submits no BUY, with the stop that made it so.
    fn record(
        &self,
        day: Date,
        error: &PreviewError,
        build_id: &str,
        now: &str,
    ) -> Result<(), TradingError>;
    /// Writes the state of the advance that ended now: `error` when it stopped.
    fn note(
        &self,
        stop: Option<&RunStop>,
        last_success: Option<Date>,
        build_id: &str,
        now: &str,
    ) -> Result<(), TradingError>;
}

/// Why an advance ended without reaching the last day.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct RunStop {
    pub(crate) code: &'static str,
    pub(crate) message: String,
    /// The day whose day loop stopped, when it was one, and whether in its decision.
    pub(crate) session: Option<Date>,
    pub(crate) in_decision: bool,
}

/// What `advance` reads of a run's definition (a [`TradingDefinition`], an operation's).
pub(crate) trait RunDefinition {
    fn run_id(&self) -> &str;
    fn strategy_id(&self) -> &str;
    fn start_day(&self) -> Result<Date, TradingError>;
    fn request(&self, to: Date) -> Result<PreviewRequest, TradingError>;
}

impl RunDefinition for TradingDefinition {
    fn run_id(&self) -> &str {
        &self.trading_id
    }
    fn strategy_id(&self) -> &str {
        &self.strategy_id
    }
    fn start_day(&self) -> Result<Date, TradingError> {
        TradingDefinition::from_day(self)
    }
    fn request(&self, to: Date) -> Result<PreviewRequest, TradingError> {
        TradingDefinition::request(self, to)
    }
}

pub struct TradingStore {
    dir: PathBuf,
    store: VersionStore,
}

impl TradingStore {
    pub fn new(data_root: &Path) -> TradingStore {
        let dir = data_root.join("tradings");
        TradingStore {
            store: VersionStore::new(dir.clone(), 't'),
            dir,
        }
    }

    /// Every Trading that was not deleted, by number.
    pub fn list(&self) -> Result<Vec<Trading>, TradingError> {
        self.store
            .ids()
            .map_err(store_error)?
            .iter()
            .filter(|id| !self.dir.join(id).join(DELETED).exists())
            .map(|id| self.get(id))
            .collect()
    }

    /// Gives each Paper Trading the holding limit of the Strategy version it runs, in its
    /// definition's `settings` (see [`crate::OperationStore::copy_slots`]; a Trading runs the
    /// one version it was made on). Each written Trading is first added to
    /// `tradings/slots_copied.ndjson`.
    pub fn copy_slots(
        &self,
        slots: &std::collections::HashMap<(String, u32), u32>,
        write: bool,
    ) -> std::result::Result<SlotsCopy, String> {
        let mut report = SlotsCopy::default();
        let mut rewrites: Vec<TradingDefinition> = Vec::new();
        for trading in self.list().map_err(|e| e.message)? {
            report.runs += 1;
            let definition = &trading.definition;
            match limit_of_versions(
                &definition.strategy_id,
                &[definition.version],
                definition.settings.max_positions,
                slots,
            ) {
                Err(why) => report
                    .conflicts
                    .push(format!("{}: {why}", definition.trading_id)),
                Ok(None) => report.unlimited += 1,
                Ok(Some(n)) if definition.settings.max_positions == Some(n) => report.already += 1,
                Ok(Some(n)) => {
                    report.copied.push((definition.trading_id.clone(), n));
                    let mut changed = definition.clone();
                    changed.settings.max_positions = Some(n);
                    rewrites.push(changed);
                }
            }
        }
        if write && report.conflicts.is_empty() && !report.copied.is_empty() {
            let record = self.dir.join(SLOTS_COPIED_FILE);
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&record)
                .map_err(|e| format!("{}: {e}", record.display()))?;
            for (id, n) in &report.copied {
                writeln!(
                    file,
                    "{}",
                    serde_json::json!({"trading_id": id, "max_positions": n})
                )
                .map_err(|e| format!("{}: {e}", record.display()))?;
            }
            file.sync_all()
                .map_err(|e| format!("{}: {e}", record.display()))?;
            for definition in &rewrites {
                self.store
                    .rewrite(&definition.trading_id, 1, definition)
                    .map_err(|e| format!("{}: {e}", definition.trading_id))?;
            }
        }
        Ok(report)
    }

    /// A deleted Trading is not found.
    pub fn get(&self, trading_id: &str) -> Result<Trading, TradingError> {
        // `is_deleted` looks at the id's form before it makes a path of it.
        if self.store.is_deleted(trading_id) {
            return Err(store_error(StoreError::NotFound));
        }
        let definition: TradingDefinition = self.store.read(trading_id, 1).map_err(store_error)?;
        if definition.trading_id != trading_id {
            return Err(corrupt(trading_id));
        }
        let stopped_at = match fs::read_to_string(self.dir.join(trading_id).join(STOPPED)) {
            Ok(text) => Some(text.trim().to_owned()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(io_error("read the stop of a Trading")(error)),
        };
        Ok(Trading {
            definition,
            stopped_at,
        })
    }

    /// Saves a new Trading; `make(trading_id)` builds its definition.
    pub fn create(
        &self,
        make: impl Fn(&str) -> TradingDefinition,
    ) -> Result<TradingDefinition, TradingError> {
        self.store
            .append(None, |id, _| make(id))
            .map_err(store_error)
    }

    /// Stops a Trading at `at` (once; stopping again keeps the first time).
    pub fn stop(&self, trading_id: &str, at: &str) -> Result<Trading, TradingError> {
        self.get(trading_id)?;
        let path = self.dir.join(trading_id).join(STOPPED);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => file
                .write_all(at.as_bytes())
                .and_then(|()| file.sync_all())
                .map_err(io_error("write the stop of a Trading"))?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_error("write the stop of a Trading")(error)),
        }
        self.get(trading_id)
    }

    /// Deletes a Trading at `at`: it is no longer listed, advanced or found. The files stay
    /// (the store only appends; its number is not reused). Deleting again is `NotFound`.
    pub fn delete(&self, trading_id: &str, at: &str) -> Result<(), TradingError> {
        self.get(trading_id)?;
        let path = self.dir.join(trading_id).join(DELETED);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => file
                .write_all(at.as_bytes())
                .and_then(|()| file.sync_all())
                .map_err(io_error("write the deletion of a Trading")),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                Err(store_error(StoreError::NotFound))
            }
            Err(error) => Err(io_error("write the deletion of a Trading")(error)),
        }
    }

    fn files(&self) -> RunFiles {
        RunFiles {
            dir: self.dir.clone(),
        }
    }

    /// The journal, oldest first. A last line without its newline was cut off while being
    /// written (it was never recorded) and is left out; the next append drops it.
    pub fn journal(&self, trading_id: &str) -> Result<Vec<JournalEntry>, TradingError> {
        self.files().journal(trading_id)
    }

    /// The area of the latest advance (a completed Preview area), when there is one.
    pub fn area(&self, trading_id: &str) -> PathBuf {
        self.files().area(trading_id)
    }

    /// The first recorded day that the latest advance no longer reproduces, if any: the
    /// journal's lines compared with the latest area. A journal line says it only for the
    /// run that appended it; an advance to a day already recorded adds no line, so this is
    /// where a run that values a recorded day differently is seen (trading.md 4.2). None
    /// when the latest run reproduces the record, and when there is no area or journal.
    pub fn restated_now(&self, trading_id: &str) -> Option<Restated> {
        self.files().restated_now(trading_id)
    }
}

/// Advances `trading_id` to the view's last observation day. The journal gets one line per
/// session after its last line (the last day only when it is empty: the days before the
/// creation are the backtest, not the forward record), each from the Preview of its start
/// day to that session, compared with the lines recorded before it; the run to the last
/// day replaces its latest area. `build_id` and `now` (UTC, RFC 3339) are written to the
/// lines. Advances run one at a time, across processes too (`tradings/advance.lock`).
pub fn advance(
    view: &View,
    data_root: &Path,
    trading_id: &str,
    build_id: &str,
    now: &str,
) -> Result<Advance, TradingError> {
    panic_if_injected(data_root, trading_id, PanicAt::BeforeAdvance);
    let store = TradingStore::new(data_root);
    let trading = store.get(trading_id)?;
    // One version from the first day, under the values it was made with.
    let segments = || {
        Ok(vec![Segment {
            from: trading.definition.start_day()?,
            version: trading.definition.version,
            values: parameter_values(&trading.definition.parameters)
                .ok_or_else(|| corrupt(trading_id))?,
        }])
    };
    advance_run(
        view,
        data_root,
        &store.files(),
        &trading.definition,
        &|_, _| segments(),
        &|| Ok(store.get(trading_id)?.stopped_at.is_some()),
        None,
        build_id,
        now,
    )
}

/// What a run asks for the versions it runs: given the days this advance records (oldest
/// first; none when it only re-runs) and the Feature library as it is now, the Strategy
/// versions and the judgment day each is used from (the first from the run's first day,
/// whatever its day), oldest first. It is called inside the advance lock, so it may record
/// the versions it decides (the rows are the run's input from then on).
pub(crate) type VersionPlan<'a> =
    &'a dyn Fn(&[Date], &qrp_feature::Library) -> Result<Vec<Segment>, TradingError>;

/// A Strategy version and the parameter values it is run under, from a judgment day on (until
/// the next segment's): the first from the run's first day, whatever its day. Values of names
/// the version does not declare are left out of its binding.
pub(crate) struct Segment {
    pub from: Date,
    pub version: u32,
    pub values: Vec<(String, ParamValue)>,
}

/// [`advance`] for any run: `files` is where its journal and area live, `plan` gives the
/// Strategy versions and parameter values it runs; `stopped` re-reads (inside the lock) whether it was stopped.
#[allow(clippy::too_many_arguments)]
pub(crate) fn advance_run<D: RunDefinition>(
    view: &View,
    data_root: &Path,
    files: &RunFiles,
    definition: &D,
    plan: VersionPlan<'_>,
    stopped: &dyn Fn() -> Result<bool, TradingError>,
    degrader: Option<&dyn Degrader>,
    build_id: &str,
    now: &str,
) -> Result<Advance, TradingError> {
    let lock = File::create(files.dir.join(LOCK)).map_err(io_error("lock the Tradings"))?;
    lock.lock().map_err(io_error("lock the Tradings"))?;
    let preview_stop = std::cell::RefCell::new(None::<PreviewError>);
    let result = advance_locked(
        view,
        data_root,
        files,
        definition,
        plan,
        stopped,
        degrader,
        build_id,
        now,
        &preview_stop,
    );
    // The state of the advance is written when it ends, whether it stopped or not.
    if let Some(degrader) = degrader
        && !matches!(&result, Ok(a) if a.outcome == "STOPPED")
    {
        let stop = match (&result, preview_stop.borrow().as_ref()) {
            (Ok(_), _) => None,
            (Err(error), Some(preview)) => Some(RunStop {
                code: error.code,
                message: error.message.clone(),
                session: preview.session,
                in_decision: preview.in_decision,
            }),
            (Err(error), None) => Some(RunStop {
                code: error.code,
                message: error.message.clone(),
                session: None,
                in_decision: false,
            }),
        };
        let last = files
            .journal(definition.run_id())
            .ok()
            .and_then(|journal| journal.last().and_then(|e| Date::parse(&e.day)));
        degrader.note(stop.as_ref(), last, build_id, now)?;
    }
    drop(lock);
    result
}

/// Version `version` of the Strategy `strategy_id` as a run reads it: its script lowered and
/// its Feature calls expanded under `library` (the Features as they are now).
pub(crate) fn expand_version(
    store: &StrategyStore,
    library: &qrp_feature::Library,
    strategy_id: &str,
    version: u32,
) -> Result<crate::definition::Expansion, TradingError> {
    let saved = store
        .get(strategy_id, version)
        .map_err(|error| match error {
            StoreError::NotFound => TradingError {
                code: "STRATEGY_NOT_FOUND",
                message: "Tradingの元のStrategyの版がありません".into(),
            },
            other => store_error(other),
        })?;
    let lowered = saved.definition().map_err(|d| TradingError {
        code: d.code,
        message: format!("Tradingの元のStrategyのscriptを読めません（{}）", d.message),
    })?;
    let expansion = lowered.expand(library).map_err(|found| {
        let first = &found[0].diagnostic;
        TradingError {
            code: first.code,
            message: format!(
                "Tradingの元のStrategyのFeatureの呼び出しを展開できません（{}）",
                first.message
            ),
        }
    })?;
    Ok(expansion)
}

#[allow(clippy::too_many_arguments)]
fn advance_locked<D: RunDefinition>(
    view: &View,
    data_root: &Path,
    files: &RunFiles,
    definition: &D,
    plan: VersionPlan<'_>,
    stopped: &dyn Fn() -> Result<bool, TradingError>,
    degrader: Option<&dyn Degrader>,
    build_id: &str,
    now: &str,
    preview_stop: &std::cell::RefCell<Option<PreviewError>>,
) -> Result<Advance, TradingError> {
    let trading_id = definition.run_id();
    let idle = |outcome| Advance {
        trading_id: trading_id.to_owned(),
        outcome,
        day: None,
        recorded: 0,
        restated: None,
        degraded: Vec::new(),
    };
    if stopped()? {
        return Ok(idle("STOPPED"));
    }
    let from = definition.start_day()?;
    let Some(coverage) = view.daily_market_coverage() else {
        return Ok(idle("WAITING"));
    };
    let Some(&to) = sessions(view, from, coverage.last).last() else {
        return Ok(idle("WAITING"));
    };
    // The Feature calls of the Strategy stand for the Features as they are now.
    let library = qrp_feature::Library::load(data_root).map_err(store_error)?;
    let store = StrategyStore::new(data_root);
    let mut journal = files.journal(trading_id)?;
    let missing = match journal.last().and_then(|e| Date::parse(&e.day)) {
        Some(last) if last >= to => Vec::new(),
        Some(last) => sessions(view, last.next(), to),
        None => vec![to],
    };
    let segments = plan(&missing, &library)?;
    // One expansion per version, however many segments run it.
    let mut expansions: Vec<(u32, crate::definition::Expansion)> = Vec::new();
    let mut at_of = Vec::with_capacity(segments.len());
    for segment in &segments {
        let at = match expansions.iter().position(|(v, _)| *v == segment.version) {
            Some(at) => at,
            None => {
                expansions.push((
                    segment.version,
                    expand_version(&store, &library, definition.strategy_id(), segment.version)?,
                ));
                expansions.len() - 1
            }
        };
        at_of.push(at);
    }
    let expanded: Vec<&Definition> = at_of
        .iter()
        .map(|&at| &expansions[at].1.definition)
        .collect();
    // The series the versions this advance runs read, as this view holds them: every line it
    // writes says so (a stop of the series' provider, or rows added later, are told from it).
    let declarations: Vec<&str> = expanded.iter().map(|d| d.declarations.as_str()).collect();
    let data_series = qrp_dsl::data_series_of(view, &declarations);
    let mut bound = Vec::with_capacity(segments.len());
    for (segment, definition) in segments.iter().zip(&expanded) {
        bound.push(declared_values(definition, &segment.values)?);
    }
    let listed: Vec<PreviewVersion<'_>> = segments
        .iter()
        .zip(&expanded)
        .zip(&bound)
        .map(|((segment, definition), parameters)| PreviewVersion {
            from: segment.from,
            definition,
            parameters,
        })
        .collect();
    let area = files.area(trading_id);
    restore_area(&area);
    let next = area.with_extension("next");
    // The days turned into days that submit no BUY by this advance.
    let degraded = std::cell::RefCell::new(Vec::<Date>::new());
    // The run of `day` into `next`, compared with the journal. A stop of the decision of a day
    // about to be recorded turns that day into one that submits no BUY (the day is recorded
    // and is the run's input from then on), and the run is made again; a stop of anything
    // else, or of a day already recorded, ends the advance.
    let run = |day: Date, journal: &[JournalEntry]| {
        let request = definition.request(day)?;
        let summary = loop {
            let _ = fs::remove_dir_all(&next);
            fs::create_dir_all(&next).map_err(io_error("create the area of a Trading"))?;
            let halted = match degrader {
                Some(degrader) => degrader.days()?,
                None => Vec::new(),
            };
            // A panic of the day loop ends this advance as a stop with its own code (an
            // operation keeps it in `status.json`): the others, the report and the next
            // day's compute go on, and the day is not turned into one without BUYs.
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                panic_if_injected(data_root, trading_id, PanicAt::DayLoop);
                preview_versions(view, &listed, &request, &halted, &next, |_| {
                    ControlFlow::Continue(())
                })
            }))
            .unwrap_or_else(|payload| Err(internal_stop(payload)));
            match ran {
                Ok(summary) => break summary,
                Err(error) => {
                    let _ = fs::remove_dir_all(&next);
                    let turned = degrader.filter(|_| error.in_decision).and_then(|degrader| {
                        let at = error.session?;
                        (missing.contains(&at) && !halted.contains(&at)).then_some((degrader, at))
                    });
                    let Some((degrader, at)) = turned else {
                        let converted = TradingError::from(error.clone());
                        *preview_stop.borrow_mut() = Some(error);
                        return Err(converted);
                    };
                    degrader.record(at, &error, build_id, now)?;
                    degraded.borrow_mut().push(at);
                }
            }
        };
        let read = PreviewArea::open(&next).map_err(io_error("read the area of a Trading"))?;
        let restated = restatement(journal, &read)?;
        Ok::<_, TradingError>((summary, read, restated))
    };
    let mut first_restated = None;
    if missing.is_empty() {
        first_restated = run(to, &journal)?.2;
    }
    for &day in &missing {
        let (summary, read, restated) = run(day, &journal)?;
        let line = entry(
            &summary,
            &read,
            day,
            build_id,
            view.number(),
            now,
            &restated,
            &data_series,
        )?;
        files.append(trading_id, &line)?;
        journal.push(line);
        first_restated = first_restated.or(restated);
    }
    keep_area(&next, &area)?;
    Ok(Advance {
        trading_id: trading_id.to_owned(),
        outcome: if missing.is_empty() {
            "UP_TO_DATE"
        } else {
            "RECORDED"
        },
        day: Some(to),
        recorded: missing.len(),
        restated: first_restated,
        degraded: degraded.into_inner(),
    })
}

/// Where the latest area waits while the finished one is put in its place.
fn old_area(area: &Path) -> PathBuf {
    area.with_extension("old")
}

/// Puts the finished `next` area where the latest one is, keeping the latest one until the
/// finished one is in place: it is moved aside, not deleted first, and moved back when the
/// placement fails. Only the two renames lie between (no directory exchange is portable to
/// every platform); a stop between them leaves the area at `area.old`, which [`restore_area`]
/// moves back at the next advance.
fn keep_area(next: &Path, area: &Path) -> Result<(), TradingError> {
    let old = old_area(area);
    let _ = fs::remove_dir_all(&old);
    let aside = area.exists();
    if aside {
        fs::rename(area, &old).map_err(io_error("keep the area of a Trading"))?;
    }
    if let Err(error) = fs::rename(next, area) {
        if aside {
            let _ = fs::rename(&old, area);
        }
        return Err(io_error("keep the area of a Trading")(error));
    }
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

/// Moves the latest area back when a stop between the two renames of [`keep_area`] left it
/// aside and none in its place.
fn restore_area(area: &Path) {
    let old = old_area(area);
    if !area.exists() && old.exists() {
        let _ = fs::rename(&old, area);
    }
}

/// The first journal line whose day the run values differently (cash, equity, or the
/// holdings' instruments and shares at that day's valuation).
fn restatement(
    journal: &[JournalEntry],
    area: &PreviewArea,
) -> Result<Option<Restated>, TradingError> {
    if journal.is_empty() {
        return Ok(None);
    }
    let failed = io_error("read the area of a Trading");
    let curve = area.equity_curve().map_err(failed)?;
    let holdings = area
        .holdings()
        .map_err(io_error("read the area of a Trading"))?;
    for e in journal {
        let Some(day) = Date::parse(&e.day) else {
            continue;
        };
        let as_of = Moment::decision(day).to_string();
        let point = curve.iter().find(|p| p.as_of == as_of);
        let mut held: Vec<(&str, u64)> = holdings
            .iter()
            .filter(|h| h.as_of == as_of)
            .map(|h| (h.instrument_id.as_str(), h.quantity))
            .collect();
        let mut recorded: Vec<(&str, u64)> = e
            .holdings
            .iter()
            .map(|h| (h.instrument_id.as_str(), h.quantity))
            .collect();
        held.sort_unstable();
        recorded.sort_unstable();
        let holdings_differ = held != recorded;
        let same = point.is_some_and(|p| p.equity == e.equity && p.cash == e.cash);
        if !same || holdings_differ {
            return Ok(Some(Restated {
                day: e.day.clone(),
                recorded_equity: e.equity,
                recorded_cash: e.cash,
                equity: point.map(|p| p.equity),
                cash: point.map(|p| p.cash),
                holdings_differ,
            }));
        }
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn entry(
    summary: &Summary,
    area: &PreviewArea,
    day: Date,
    build_id: &str,
    view: u64,
    now: &str,
    restated: &Option<Restated>,
    data_series: &Option<serde_json::Value>,
) -> Result<JournalEntry, TradingError> {
    let open = Moment::open(day).to_string();
    let fills = area
        .fills()
        .map_err(io_error("read the area of a Trading"))?
        .into_iter()
        .filter(|f| f.fill_time == open)
        .collect();
    Ok(JournalEntry {
        day: day.to_string(),
        recorded_at: now.to_owned(),
        build_id: build_id.to_owned(),
        view,
        cash: summary.result.final_cash,
        equity: summary.result.final_equity,
        holdings: summary.open_holdings.clone(),
        fills,
        next_orders: summary.open_orders.clone(),
        restated: restated.clone(),
        data_series: data_series.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir_with(path: &Path, file: &str, text: &str) {
        fs::create_dir_all(path).unwrap();
        fs::write(path.join(file), text).unwrap();
    }

    /// A placement that fails leaves the latest area as it was (the previous result stays).
    #[test]
    fn a_failed_placement_keeps_the_previous_area() {
        let root = tempfile::tempdir().unwrap();
        let area = root.path().join("area");
        dir_with(&area, "equity", "previous");
        // The new area is not there to be placed.
        let error = keep_area(&root.path().join("area.next"), &area).unwrap_err();
        assert_eq!(error.code, "TRADING_STORE_UNAVAILABLE");
        assert_eq!(fs::read_to_string(area.join("equity")).unwrap(), "previous");
    }

    /// A stop between the two renames leaves the area aside; the next advance puts it back.
    #[test]
    fn an_area_left_aside_is_put_back() {
        let root = tempfile::tempdir().unwrap();
        let area = root.path().join("area");
        dir_with(&old_area(&area), "equity", "previous");
        restore_area(&area);
        assert_eq!(fs::read_to_string(area.join("equity")).unwrap(), "previous");
        assert!(!old_area(&area).exists());
        // With an area in place, the one aside is a leftover and stays out of its way.
        dir_with(&old_area(&area), "equity", "leftover");
        restore_area(&area);
        assert_eq!(fs::read_to_string(area.join("equity")).unwrap(), "previous");
    }

    #[test]
    fn a_placement_replaces_the_previous_area() {
        let root = tempfile::tempdir().unwrap();
        let (area, next) = (root.path().join("area"), root.path().join("area.next"));
        dir_with(&area, "equity", "previous");
        dir_with(&next, "equity", "latest");
        keep_area(&next, &area).unwrap();
        assert_eq!(fs::read_to_string(area.join("equity")).unwrap(), "latest");
        assert!(!next.exists());
        // Nor is the first area missing a previous one.
        let (area, next) = (root.path().join("first"), root.path().join("first.next"));
        dir_with(&next, "equity", "latest");
        keep_area(&next, &area).unwrap();
        assert_eq!(fs::read_to_string(area.join("equity")).unwrap(), "latest");
    }
}
