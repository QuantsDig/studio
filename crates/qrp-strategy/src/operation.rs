//! Operations (the successor of the Paper Trading): a saved
//! Strategy version run from its start day on a virtual account of its own, advanced day by
//! day with the very same `advance` as the Paper Trading (so an operation and a Trading of
//! the same definition record the same journal, bit for bit).
//!
//! `operations/o<n>/1.json` holds the definition (written once, through
//! [`qrp_data::versions`]); `operations/o<n>/settings.ndjson` the changes of its settings
//! (appended, never rewritten; a change takes effect on the next judgment day, never
//! backwards); `stopped` and `deleted` the time of the stop and of the deletion;
//! `versions.ndjson` the Strategy version it runs from each judgment day on (appended, never
//! rewritten; absent: the definition's version on every day, which is what every operation
//! made before it ran); `journal.ndjson` and `area/` what the advances made. `operations/advance.lock` keeps
//! advances one at a time across processes.
//!
//! In this first stage the budget is the account's whole cash (`budget_jpy` equals the
//! initial cash and the profit is reinvested): a request to change either is refused
//! (`OPERATION_SETTING_NOT_SUPPORTED`), because the run does not yet read them. A virtual
//! account is stopped one way: a stopped operation is never resumed.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use qrp_data::versions::{StoreError, VersionStore};
use qrp_data::{Date, View};
use qrp_dsl::ParamValue;
use qrp_engine::{Costs, Decimal};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::area::PreviewArea;
use crate::bound::{BoundInput, BoundNote, BoundProposal, BoundSide, bound_proposals};
use crate::follow::{NotRunnable, Switch, check_version, plan_switch, version_for_day};
use crate::ndjson;
use crate::preview::PreviewError;
use crate::preview::PreviewRequest;
use crate::preview::{bind, declarations, declared_values};
use crate::providers::Provider;
use crate::run_params::{
    SLOTS_COPIED_FILE, SettingsRecord, SlotsCopy, limit_of_versions, parameter_values,
};
use crate::store::StrategyStore;
use crate::trading::{
    ADVANCE_INTERNAL, Advance, Degrader, JournalEntry, PanicAt, Restated, RunDefinition, RunFiles,
    RunStop, Segment, TradingError, advance_run, expand_version, panic_if_injected, panic_words,
};

const SETTINGS: &str = "settings.ndjson";
const STOPPED: &str = "stopped";
const DELETED: &str = "deleted";
const SETTINGS_LOCK: &str = "settings.lock";
/// The lock of the advances (trading.rs): held while a switch is written.
const ADVANCE_LOCK: &str = "advance.lock";
const DEGRADED: &str = "degraded.ndjson";
const VERSIONS: &str = "versions.ndjson";
const STATUS: &str = "status.json";
const LEDGER: &str = "ledger.ndjson";

/// The account an operation runs on: the virtual account (dedicated to the operation, its
/// cash the operation's own computation), or a QRP account bound to a broker's
/// (docs/spec/live.md §3): the computation still runs from `initial_cash` (the operation's
/// allotment) as its twin, and the orders it gives are sent to the account and kept in the
/// operation's ledger.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccountKind {
    Virtual,
    Bound,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct OperationAccount {
    pub kind: AccountKind,
    /// The QRP account (`a<n>`) of a bound operation; none for a virtual one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// Yen, as a decimal string.
    pub initial_cash: String,
}

/// One operation as created (never changed afterwards; the settings that may change live in
/// the settings history).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct OperationDefinition {
    pub operation_id: String,
    pub name: Option<String>,
    pub strategy_id: String,
    pub version: u32,
    /// Every declared parameter's value, as the Preview request takes them.
    pub parameters: Map<String, Value>,
    /// The first observation day (`YYYY-MM-DD`).
    pub from: String,
    pub account: OperationAccount,
    /// The commission rate of [`Provider::Rate`]; 0 for the other providers.
    pub commission_rate: f64,
    pub slippage_bps: f64,
    #[serde(default)]
    pub provider: Provider,
    /// The Settings when it was created.
    pub settings: SettingsRecord,
    /// Yen, as a decimal string; the settings history may change it later.
    pub budget_jpy: String,
    /// Whether the profit is reinvested; the settings history may change it later.
    pub reinvest: bool,
    /// The order among the operations that use one account (smaller first).
    pub priority: u32,
    /// UTC, RFC 3339.
    pub created_at: String,
}

impl RunDefinition for OperationDefinition {
    fn run_id(&self) -> &str {
        &self.operation_id
    }
    fn strategy_id(&self) -> &str {
        &self.strategy_id
    }
    fn start_day(&self) -> Result<Date, TradingError> {
        Date::parse(&self.from).ok_or_else(|| corrupt(&self.operation_id))
    }
    fn request(&self, to: Date) -> Result<PreviewRequest, TradingError> {
        Ok(PreviewRequest {
            holding: self.settings.holding(),
            from: self.start_day()?,
            to,
            initial_cash: self
                .account
                .initial_cash
                .parse::<Decimal>()
                .map_err(|_| corrupt(&self.operation_id))?,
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

/// One change of the settings: only the fields that changed, each as `[before, after]`.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct SettingsChange {
    /// 2, 3, ... (the definition is settings version 1).
    pub n: u32,
    /// When it was made (UTC, RFC 3339).
    pub at: String,
    /// The first judgment day it applies to (`YYYY-MM-DD`).
    pub effective_from: String,
    pub changes: Map<String, Value>,
    /// `manual` (a change asked for) or `created` (the change of the operation's creation).
    pub source: String,
    pub memo: Option<String>,
}

/// What a request to change the settings names (only the fields to change).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct SettingsRequest {
    pub budget_jpy: Option<String>,
    pub reinvest: Option<bool>,
    /// `false` stops the operation (one way); `true` on a stopped one is refused.
    pub batch_enabled: Option<bool>,
    pub priority: Option<u32>,
    /// New values of parameters, by name (only those to change).
    pub parameters: Option<Map<String, Value>>,
    /// Whether the operation follows its Strategy's latest version from the effective day
    /// (the version of each judgment day is decided as [`crate::follow::version_for_day`] does;
    /// `false` keeps the version in force).
    pub follow: Option<bool>,
    pub memo: Option<String>,
}

/// One change of the Strategy version an operation runs, from a judgment day on
/// (`versions.ndjson`). The run's input of that day on: a daily run and a run of the whole
/// period given the same rows agree bit for bit.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct VersionRow {
    /// 1, 2, ...
    pub n: u32,
    /// The first judgment day the version is used (`YYYY-MM-DD`).
    pub from: String,
    pub version: u32,
    /// `created`, `follow` (the latest version saved before the judgment time), `manual` (a
    /// person switched to the latest version, having seen what becomes of the parameters),
    /// `fallback` (the newer version could not run and the one before it went on) or `migration` (an
    /// operation made before the versions were recorded, moved to follow the Strategy).
    pub source: String,
    /// When the version was saved (UTC, RFC 3339), when known.
    #[serde(default)]
    pub saved_at: Option<String>,
    /// For `fallback`: the version that could not run, and why.
    #[serde(default)]
    pub wanted_version: Option<u32>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    /// When it was written (UTC, RFC 3339), with the build.
    pub at: String,
    pub build_id: String,
}

/// The settings that may change, as they stand on a day.
#[derive(Clone, PartialEq, Debug)]
pub struct CurrentSettings {
    pub budget_jpy: String,
    pub reinvest: bool,
    pub priority: u32,
    /// The latest settings version applied (1 when none changed).
    pub settings_version: u32,
    /// Whether the operation follows the Strategy's latest version (absent: the version of the
    /// definition on every day).
    pub follow: bool,
    /// The value of every parameter the operation holds (the definition's, then the changes).
    pub parameters: Map<String, Value>,
}

/// What switching an operation to its Strategy's latest version would do
/// ([`OperationStore::switch_plan`]).
#[derive(Clone, PartialEq, Debug)]
pub struct SwitchPlan {
    pub in_force: u32,
    /// The latest saved version (the one in force when nothing newer was saved).
    pub latest: u32,
    /// When the latest was saved, when it is newer than the one in force.
    pub saved_at: Option<String>,
    /// `None` when nothing newer was saved; else what becomes of the parameter values, or why
    /// the version cannot run.
    pub outcome: Option<Result<Switch, NotRunnable>>,
}

/// An operation, whether it was stopped and its settings history.
#[derive(Clone, PartialEq, Debug)]
pub struct Operation {
    pub definition: OperationDefinition,
    /// UTC, RFC 3339; a stopped operation is not advanced any more and never resumed.
    pub stopped_at: Option<String>,
    pub history: Vec<SettingsChange>,
    /// The rows of `versions.ndjson`, oldest first (none for an operation made before it).
    pub versions: Vec<VersionRow>,
}

impl Operation {
    /// The settings as they stand on the judgment day `day` (`YYYY-MM-DD`): the changes
    /// whose `effective_from` is not after it. `None` is the latest, whatever the day.
    pub fn settings_as_of(&self, day: Option<&str>) -> CurrentSettings {
        let mut now = CurrentSettings {
            budget_jpy: self.definition.budget_jpy.clone(),
            reinvest: self.definition.reinvest,
            priority: self.definition.priority,
            settings_version: 1,
            follow: false,
            parameters: self.definition.parameters.clone(),
        };
        for change in &self.history {
            if day.is_some_and(|d| change.effective_from.as_str() > d) {
                continue;
            }
            for (field, pair) in &change.changes {
                let after = pair.get(1);
                match field.as_str() {
                    "budget_jpy" => {
                        if let Some(Value::String(s)) = after {
                            now.budget_jpy = s.clone();
                        }
                    }
                    "reinvest" => {
                        if let Some(Value::Bool(b)) = after {
                            now.reinvest = *b;
                        }
                    }
                    "priority" => {
                        if let Some(p) = after.and_then(Value::as_u64) {
                            now.priority = p as u32;
                        }
                    }
                    "follow" => {
                        if let Some(Value::Bool(b)) = after {
                            now.follow = *b;
                        }
                    }
                    // `{name: [before, after]}`; a null after leaves the name out.
                    "parameters" => {
                        if let Value::Object(named) = pair {
                            for (name, pair) in named {
                                match pair.get(1) {
                                    Some(Value::Null) => {
                                        now.parameters.remove(name);
                                    }
                                    Some(value) => {
                                        now.parameters.insert(name.clone(), value.clone());
                                    }
                                    None => {}
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            now.settings_version = change.n;
        }
        now
    }

    /// Whether the daily batch advances it (not stopped).
    pub fn batch_enabled(&self) -> bool {
        self.stopped_at.is_none()
    }

    /// The versions it runs, from the judgment day each is used on, oldest first. An
    /// operation with no `versions.ndjson` runs the definition's version from its first day.
    pub fn version_history(&self) -> Vec<VersionRow> {
        if !self.versions.is_empty() {
            return self.versions.clone();
        }
        vec![VersionRow {
            n: 1,
            from: self.definition.from.clone(),
            version: self.definition.version,
            source: "created".into(),
            saved_at: None,
            wanted_version: None,
            code: None,
            message: None,
            at: self.definition.created_at.clone(),
            build_id: String::new(),
        }]
    }

    /// The version it runs on the judgment day `day` (`YYYY-MM-DD`): the last row whose
    /// `from` is not after it; the definition's version before the first row.
    pub fn version_on(&self, day: &str) -> u32 {
        self.versions
            .iter()
            .rev()
            .find(|row| row.from.as_str() <= day)
            .map_or(self.definition.version, |row| row.version)
    }

    /// The newer version of the Strategy the operation waits for: the one the latest row
    /// (a `fallback`) says could not run, with why. None when the latest row is not one.
    pub fn waiting_version(&self) -> Option<(u32, &str, &str)> {
        let row = self
            .versions
            .last()
            .filter(|row| row.source == "fallback")?;
        Some((
            row.wanted_version?,
            row.code.as_deref()?,
            row.message.as_deref().unwrap_or_default(),
        ))
    }

    /// The version in force now: the latest row's, or the definition's.
    pub fn version_in_force(&self) -> u32 {
        self.versions
            .last()
            .map_or(self.definition.version, |row| row.version)
    }
}

/// The materials of the effective budget, all in yen
/// and all facts: the screen builds the formula from them.
#[derive(Clone, PartialEq, Debug)]
pub struct EffectiveBudget {
    pub as_of_day: String,
    /// The operation's ledger cash.
    pub operation_cash: f64,
    /// The cost of the holdings, taken as the entry price times the shares (the costs are
    /// not in it) [approximation].
    pub held_cost: f64,
    pub usable: f64,
    /// The account's buying power: for a virtual account, derived from the ledger.
    pub account_available: Option<f64>,
    /// Where `account_available` comes from: `ledger` for a virtual account.
    pub account_available_source: &'static str,
    pub earlier_in_order: f64,
    pub effective: f64,
    /// `operation`, `account`, `equal` or `unknown`: which side of the `min` is smaller.
    pub smaller_side: &'static str,
}

/// The book as of the latest journal line.
#[derive(Clone, PartialEq, Debug)]
pub struct Book {
    pub day: String,
    pub cash: f64,
    pub holdings_value: f64,
    pub equity: f64,
}

/// `min(usable, account_available - earlier_in_order)` and which side is smaller.
/// `usable` is the budget plus the cumulative profit less the cost held when the profit is
/// reinvested (the ledger cash), else the ledger cash capped by the budget less the cost held.
pub fn effective_budget(
    as_of_day: &str,
    operation_cash: f64,
    held_cost: f64,
    budget: f64,
    reinvest: bool,
    account_available: Option<f64>,
    earlier_in_order: f64,
) -> EffectiveBudget {
    let usable = if reinvest {
        operation_cash
    } else {
        operation_cash.min(budget - held_cost)
    };
    let (effective, smaller_side) = match account_available {
        None => (usable, "unknown"),
        Some(account) => {
            let account_side = account - earlier_in_order;
            let side = if usable < account_side {
                "operation"
            } else if usable > account_side {
                "account"
            } else {
                "equal"
            };
            (usable.min(account_side), side)
        }
    };
    EffectiveBudget {
        as_of_day: as_of_day.to_owned(),
        operation_cash,
        held_cost,
        usable,
        account_available,
        account_available_source: if account_available.is_some() {
            "ledger"
        } else {
            "none"
        },
        earlier_in_order,
        effective,
        smaller_side,
    }
}

pub struct OperationStore {
    data_root: PathBuf,
    dir: PathBuf,
    store: VersionStore,
}

impl OperationStore {
    pub fn new(data_root: &Path) -> OperationStore {
        let dir = data_root.join("operations");
        OperationStore {
            data_root: data_root.to_owned(),
            store: VersionStore::new(dir.clone(), 'o'),
            dir,
        }
    }

    /// Every operation that was not deleted, by number.
    pub fn list(&self) -> Result<Vec<Operation>, TradingError> {
        self.store
            .ids()
            .map_err(store_error)?
            .iter()
            .filter(|id| !self.dir.join(id).join(DELETED).exists())
            .map(|id| self.get(id))
            .collect()
    }

    /// Gives each operation the holding limit of the Strategy versions it ran (the creation's
    /// version and every version of `versions.ndjson`), in its definition's `settings`: the
    /// limit left the Strategy, and the operation keeps what its versions held so that its
    /// results do not change (docs/spec/operations.md). `slots` is
    /// [`StrategyStore::slots_by_version`]. An operation whose versions held different
    /// limits, or that holds another limit already, is not written and is reported. Each
    /// written operation is first added to `operations/slots_copied.ndjson`. With `write`
    /// false only the check is done. Running it again changes nothing.
    pub fn copy_slots(
        &self,
        slots: &std::collections::HashMap<(String, u32), u32>,
        write: bool,
    ) -> std::result::Result<SlotsCopy, String> {
        let mut report = SlotsCopy::default();
        let mut rewrites: Vec<OperationDefinition> = Vec::new();
        for operation in self.list().map_err(|e| e.message)? {
            report.runs += 1;
            let definition = &operation.definition;
            let mut versions = vec![definition.version];
            versions.extend(operation.versions.iter().map(|row| row.version));
            match limit_of_versions(
                &definition.strategy_id,
                &versions,
                definition.settings.max_positions,
                slots,
            ) {
                Err(why) => report
                    .conflicts
                    .push(format!("{}: {why}", definition.operation_id)),
                Ok(None) => report.unlimited += 1,
                Ok(Some(n)) if definition.settings.max_positions == Some(n) => report.already += 1,
                Ok(Some(n)) => {
                    report.copied.push((definition.operation_id.clone(), n));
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
                    serde_json::json!({"operation_id": id, "max_positions": n})
                )
                .map_err(|e| format!("{}: {e}", record.display()))?;
            }
            file.sync_all()
                .map_err(|e| format!("{}: {e}", record.display()))?;
            for definition in &rewrites {
                self.store
                    .rewrite(&definition.operation_id, 1, definition)
                    .map_err(|e| format!("{}: {e}", definition.operation_id))?;
            }
        }
        Ok(report)
    }

    /// A deleted operation is not found.
    pub fn get(&self, operation_id: &str) -> Result<Operation, TradingError> {
        // `is_deleted` looks at the id's form before it makes a path of it.
        if self.store.is_deleted(operation_id) {
            return Err(store_error(StoreError::NotFound));
        }
        let definition: OperationDefinition =
            self.store.read(operation_id, 1).map_err(store_error)?;
        if definition.operation_id != operation_id {
            return Err(corrupt(operation_id));
        }
        let stopped_at = match fs::read_to_string(self.dir.join(operation_id).join(STOPPED)) {
            Ok(text) => Some(text.trim().to_owned()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(io_error("read the stop of an operation")(error)),
        };
        let history = self.history(operation_id)?;
        let versions = self.versions(operation_id)?;
        Ok(Operation {
            definition,
            stopped_at,
            history,
            versions,
        })
    }

    /// Saves a new operation; `make(operation_id)` builds its definition. The account's
    /// budget is its whole cash in this stage: anything else is refused.
    pub fn create(
        &self,
        make: impl Fn(&str) -> OperationDefinition,
    ) -> Result<OperationDefinition, TradingError> {
        self.store
            .append(None, |id, _| {
                let mut definition = make(id);
                definition.operation_id = id.to_owned();
                definition
            })
            .map_err(store_error)
    }

    /// The settings changes, oldest first.
    pub fn history(&self, operation_id: &str) -> Result<Vec<SettingsChange>, TradingError> {
        ndjson::read(&self.dir.join(operation_id).join(SETTINGS)).map_err(|error| match error {
            ndjson::ReadError::Io(error) => io_error("read the settings history")(error),
            ndjson::ReadError::Corrupt => corrupt(operation_id),
        })
    }

    /// The rows of `versions.ndjson`, oldest first (none when the file is absent).
    pub fn versions(&self, operation_id: &str) -> Result<Vec<VersionRow>, TradingError> {
        ndjson::read(&self.dir.join(operation_id).join(VERSIONS)).map_err(|error| match error {
            ndjson::ReadError::Io(error) => io_error("read the versions")(error),
            ndjson::ReadError::Corrupt => corrupt(operation_id),
        })
    }

    /// Appends the settings changes by which a followed version's newly declared parameters
    /// get their declared defaults (`(effective_from, {name: value})`; the value before each is
    /// `null`), with source `follow`. Under the settings lock, numbered after the changes
    /// already there.
    fn append_settings(
        &self,
        operation_id: &str,
        fills: Fills,
        at: &str,
    ) -> Result<(), TradingError> {
        if fills.is_empty() {
            return Ok(());
        }
        let lock =
            File::create(self.dir.join(SETTINGS_LOCK)).map_err(io_error("lock the settings"))?;
        lock.lock().map_err(io_error("lock the settings"))?;
        let last = self
            .history(operation_id)?
            .last()
            .map_or(1, |change| change.n);
        for (n, (effective_from, given)) in (last + 1..).zip(fills) {
            let named: Map<String, Value> = given
                .into_iter()
                .map(|(name, value)| (name, pair(Value::Null, value)))
                .collect();
            let mut changes = Map::new();
            changes.insert("parameters".into(), Value::Object(named));
            let change = SettingsChange {
                n,
                at: at.to_owned(),
                effective_from,
                changes,
                source: "follow".into(),
                memo: None,
            };
            ndjson::append(&self.dir.join(operation_id).join(SETTINGS), &change)
                .map_err(io_error("write the settings history"))?;
        }
        Ok(())
    }

    /// Appends the version rows `rows` (their `n` continues the file's). Rows only ever
    /// join the end, one run at a time (`advance.lock` held by the caller).
    pub fn append_versions(
        &self,
        operation_id: &str,
        rows: Vec<VersionRow>,
    ) -> Result<(), TradingError> {
        let dir = self.dir.join(operation_id);
        let mut n = self.versions(operation_id)?.last().map_or(0, |row| row.n);
        for mut row in rows {
            n += 1;
            row.n = n;
            ndjson::append(&dir.join(VERSIONS), &row).map_err(io_error("write the versions"))?;
        }
        Ok(())
    }

    /// What switching the operation to its Strategy's latest version would do to the parameter
    /// values it holds, with `given` (values for the names of the latest version) laid over
    /// them. Writes nothing.
    pub fn switch_plan(
        &self,
        operation_id: &str,
        given: &Map<String, Value>,
    ) -> Result<SwitchPlan, TradingError> {
        let operation = self.get(operation_id)?;
        let strategy_id = &operation.definition.strategy_id;
        let strategies = StrategyStore::new(&self.data_root);
        let saved = strategies.saved_times(strategy_id).map_err(store_error)?;
        let in_force = operation.version_in_force();
        let (latest, saved_at) = saved
            .iter()
            .max_by_key(|(version, _)| *version)
            .map_or((in_force, None), |(version, at)| {
                (*version, Some(at.clone()))
            });
        if latest <= in_force {
            return Ok(SwitchPlan {
                in_force,
                latest: in_force,
                saved_at: None,
                outcome: None,
            });
        }
        let mut held = operation.settings_as_of(None).parameters;
        for (name, value) in given {
            held.insert(name.clone(), value.clone());
        }
        let rejected = |message: String| TradingError {
            code: "OPERATION_PARAMETER_REJECTED",
            message,
        };
        let values =
            parameter_values(&held).ok_or_else(|| rejected("値は数か真偽値で指定します".into()))?;
        let library = qrp_feature::Library::load(&self.data_root).map_err(store_error)?;
        let outcome = plan_switch(
            &strategies,
            &library,
            strategy_id,
            in_force,
            latest,
            &values,
        );
        if let Ok(switch) = &outcome
            && let Some(name) = given
                .keys()
                .find(|name| !switch.carried.iter().any(|(c, _)| c == *name))
        {
            return Err(rejected(format!("新しい内容は ${name} を宣言していません")));
        }
        Ok(SwitchPlan {
            in_force,
            latest,
            saved_at,
            outcome: Some(outcome),
        })
    }

    /// Switches the operation to its Strategy's latest version from the judgment day
    /// `effective_from` (a day not yet recorded), a person having seen [`Self::switch_plan`]:
    /// the values of `given` and the defaults of the newly declared names are written to the
    /// settings history, then the row (`manual`) to `versions.ndjson`. The values the new
    /// version does not declare stay in the history and stop having any effect. Refused,
    /// nothing written, when there is no newer version, the version cannot run (its code) or
    /// the operation was stopped.
    pub fn switch_version(
        &self,
        operation_id: &str,
        given: &Map<String, Value>,
        at: &str,
        effective_from: &str,
        build_id: &str,
    ) -> Result<Operation, TradingError> {
        if Date::parse(effective_from).is_none() {
            return Err(TradingError {
                code: "OPERATION_SETTING_INVALID",
                message: format!("効力日が日付ではありません: {effective_from}"),
            });
        }
        std::fs::create_dir_all(&self.dir).map_err(io_error("lock the operations"))?;
        // No advance decides a day while the switch is written.
        let advance =
            File::create(self.dir.join(ADVANCE_LOCK)).map_err(io_error("lock the operations"))?;
        advance.lock().map_err(io_error("lock the operations"))?;
        let operation = self.get(operation_id)?;
        if operation.stopped_at.is_some() {
            return Err(TradingError {
                code: "OPERATION_SWITCH_REFUSED",
                message: "停止した運用は切り替えられません".into(),
            });
        }
        let plan = self.switch_plan(operation_id, given)?;
        let switch = match plan.outcome {
            None => {
                return Err(TradingError {
                    code: "OPERATION_SWITCH_REFUSED",
                    message: "いま動いている内容より新しい保存はありません".into(),
                });
            }
            Some(Err(why)) => {
                return Err(TradingError {
                    code: why.code,
                    message: why.message,
                });
            }
            Some(Ok(switch)) => switch,
        };
        let held = operation.settings_as_of(None).parameters;
        let mut named = Map::new();
        for (name, value) in given {
            if held.get(name) != Some(value) {
                named.insert(
                    name.clone(),
                    pair(
                        held.get(name).cloned().unwrap_or(Value::Null),
                        value.clone(),
                    ),
                );
            }
        }
        for (name, value) in &switch.filled {
            named.insert(name.clone(), pair(Value::Null, json_value(*value)));
        }
        if !named.is_empty() {
            let lock = File::create(self.dir.join(SETTINGS_LOCK))
                .map_err(io_error("lock the settings"))?;
            lock.lock().map_err(io_error("lock the settings"))?;
            let n = self.history(operation_id)?.last().map_or(1, |c| c.n) + 1;
            let mut changes = Map::new();
            changes.insert("parameters".into(), Value::Object(named));
            let change = SettingsChange {
                n,
                at: at.to_owned(),
                effective_from: effective_from.to_owned(),
                changes,
                source: "manual".into(),
                memo: None,
            };
            ndjson::append(&self.dir.join(operation_id).join(SETTINGS), &change)
                .map_err(io_error("write the settings history"))?;
        }
        self.append_versions(
            operation_id,
            vec![VersionRow {
                n: 0,
                from: effective_from.to_owned(),
                version: plan.latest,
                source: "manual".into(),
                saved_at: plan.saved_at,
                wanted_version: None,
                code: None,
                message: None,
                at: at.to_owned(),
                build_id: build_id.to_owned(),
            }],
        )?;
        drop(advance);
        self.get(operation_id)
    }

    /// The `{name: [before, after]}` of the parameters of `given` whose value differs from
    /// `held`, after checking that the operation runs under the new values: each name is
    /// declared by the version in force and each value fits its declaration (the Strategy binds
    /// them). `OPERATION_PARAMETER_REJECTED` otherwise, with why.
    fn check_parameters(
        &self,
        operation: &Operation,
        held: &Map<String, Value>,
        given: &Map<String, Value>,
    ) -> Result<Map<String, Value>, TradingError> {
        let rejected = |message: String| TradingError {
            code: "OPERATION_PARAMETER_REJECTED",
            message,
        };
        let library = qrp_feature::Library::load(&self.data_root).map_err(store_error)?;
        let strategies = StrategyStore::new(&self.data_root);
        let version = operation.version_in_force();
        let expansion = expand_version(
            &strategies,
            &library,
            &operation.definition.strategy_id,
            version,
        )?;
        let declared =
            declarations(&expansion.definition).map_err(|e| rejected(e.message.clone()))?;
        let mut now = held.clone();
        let mut changed = Map::new();
        for (name, value) in given {
            if !declared.iter().any(|(d, _)| d == name) {
                return Err(rejected(format!(
                    "いま動いている内容は ${name} を宣言していません"
                )));
            }
            if held.get(name) != Some(value) {
                changed.insert(
                    name.clone(),
                    pair(
                        held.get(name).cloned().unwrap_or(Value::Null),
                        value.clone(),
                    ),
                );
            }
            now.insert(name.clone(), value.clone());
        }
        let values =
            parameter_values(&now).ok_or_else(|| rejected("値は数か真偽値で指定します".into()))?;
        bind(
            &expansion.definition,
            &declared_values(&expansion.definition, &values).map_err(|e| rejected(e.message))?,
        )
        .map_err(|e| rejected(e.message))?;
        Ok(changed)
    }

    /// Changes the settings named in `request`; the change applies from the judgment day
    /// `effective_from` and is appended to the history (a request that changes nothing
    /// appends nothing). Refused as a whole, nothing written, when a field cannot change:
    /// the budget and the reinvestment (`OPERATION_SETTING_NOT_SUPPORTED`), resuming a
    /// stopped operation (`CANNOT_RESUME_VIRTUAL`).
    pub fn change_settings(
        &self,
        operation_id: &str,
        request: &SettingsRequest,
        at: &str,
        effective_from: &str,
    ) -> Result<Operation, TradingError> {
        self.change_settings_by(operation_id, request, at, effective_from, "manual")
    }

    /// Makes a new operation follow its Strategy's latest version from its first day: the
    /// change of its creation (`created`), written under the settings lock like every change.
    pub fn follow_from_creation(
        &self,
        operation_id: &str,
        at: &str,
        from: &str,
    ) -> Result<Operation, TradingError> {
        let request = SettingsRequest {
            follow: Some(true),
            ..SettingsRequest::default()
        };
        self.change_settings_by(operation_id, &request, at, from, "created")
    }

    fn change_settings_by(
        &self,
        operation_id: &str,
        request: &SettingsRequest,
        at: &str,
        effective_from: &str,
        source: &str,
    ) -> Result<Operation, TradingError> {
        if Date::parse(effective_from).is_none() {
            return Err(TradingError {
                code: "OPERATION_SETTING_INVALID",
                message: format!("効力日が日付ではありません: {effective_from}"),
            });
        }
        std::fs::create_dir_all(&self.dir).map_err(io_error("lock the settings"))?;
        let lock =
            File::create(self.dir.join(SETTINGS_LOCK)).map_err(io_error("lock the settings"))?;
        lock.lock().map_err(io_error("lock the settings"))?;
        let operation = self.get(operation_id)?;
        let latest = operation.settings_as_of(None);
        let mut changes = Map::new();
        if let Some(budget) = &request.budget_jpy
            && *budget != latest.budget_jpy
        {
            return Err(TradingError {
                code: "OPERATION_SETTING_NOT_SUPPORTED",
                message: "予算の変更はまだ使えません（運用の予算は口座の現金全体です）".into(),
            });
        }
        if let Some(reinvest) = request.reinvest
            && reinvest != latest.reinvest
        {
            return Err(TradingError {
                code: "OPERATION_SETTING_NOT_SUPPORTED",
                message: "再投資の切り替えはまだ使えません（利益は再投資されます）".into(),
            });
        }
        let stop = match request.batch_enabled {
            Some(true) if !operation.batch_enabled() => {
                return Err(TradingError {
                    code: "CANNOT_RESUME_VIRTUAL",
                    message: "仮想口座の運用は停止すると再開できません。新しい運用を作ってください"
                        .into(),
                });
            }
            Some(false) if operation.batch_enabled() => {
                changes.insert(
                    "batch_enabled".into(),
                    pair(Value::Bool(true), Value::Bool(false)),
                );
                true
            }
            _ => false,
        };
        if let Some(priority) = request.priority
            && priority != latest.priority
        {
            changes.insert(
                "priority".into(),
                pair(latest.priority.into(), priority.into()),
            );
        }
        if let Some(follow) = request.follow
            && follow != latest.follow
        {
            changes.insert("follow".into(), pair(latest.follow.into(), follow.into()));
        }
        if let Some(given) = &request.parameters {
            let changed = self.check_parameters(&operation, &latest.parameters, given)?;
            if !changed.is_empty() {
                changes.insert("parameters".into(), Value::Object(changed));
            }
        }
        if changes.is_empty() {
            return Ok(operation);
        }
        // The stop is what matters most: it is written first.
        if stop {
            self.write_stopped(operation_id, at)?;
        }
        let change = SettingsChange {
            n: latest.settings_version + 1,
            at: at.to_owned(),
            effective_from: effective_from.to_owned(),
            changes,
            source: source.into(),
            memo: request.memo.clone(),
        };
        ndjson::append(&self.dir.join(operation_id).join(SETTINGS), &change)
            .map_err(io_error("write the settings history"))?;
        drop(lock);
        self.get(operation_id)
    }

    /// Stops an operation at `at` (one way; stopping again keeps the first time).
    pub fn stop(
        &self,
        operation_id: &str,
        at: &str,
        effective_from: &str,
    ) -> Result<Operation, TradingError> {
        self.change_settings(
            operation_id,
            &SettingsRequest {
                batch_enabled: Some(false),
                ..SettingsRequest::default()
            },
            at,
            effective_from,
        )
    }

    /// Writes the state of an advance that ended on `error` after its days were run (the
    /// proposals of the night could not be written, or the advance panicked outside the day
    /// loop): the stop the screen's notice and the morning report tell. `status.json` keeps its
    /// form; the next advance that gets through writes it as `ok` again.
    pub fn note_failed(
        &self,
        operation_id: &str,
        error: &TradingError,
        build_id: &str,
        now: &str,
    ) -> Result<(), TradingError> {
        let last = self
            .journal(operation_id)?
            .last()
            .and_then(|entry| Date::parse(&entry.day));
        OperationDegrader {
            dir: self.dir.join(operation_id),
        }
        .note(
            Some(&RunStop {
                code: error.code,
                message: error.message.clone(),
                session: None,
                in_decision: false,
            }),
            last,
            build_id,
            now,
        )
    }

    fn write_stopped(&self, operation_id: &str, at: &str) -> Result<(), TradingError> {
        let path = self.dir.join(operation_id).join(STOPPED);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => file
                .write_all(at.as_bytes())
                .and_then(|()| file.sync_all())
                .map_err(io_error("write the stop of an operation")),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(io_error("write the stop of an operation")(error)),
        }
    }

    /// Deletes an operation at `at`: it is no longer listed, advanced or found. The files
    /// stay (the store only appends; its number is not reused). An operation the daily
    /// batch still advances is refused (`OPERATION_ACTIVE`); deleting again is `NotFound`.
    pub fn delete(&self, operation_id: &str, at: &str) -> Result<(), TradingError> {
        let operation = self.get(operation_id)?;
        if operation.batch_enabled() {
            return Err(TradingError {
                code: "OPERATION_ACTIVE",
                message: "日バッチの対象の運用は、先に停止してください".into(),
            });
        }
        let path = self.dir.join(operation_id).join(DELETED);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => file
                .write_all(at.as_bytes())
                .and_then(|()| file.sync_all())
                .map_err(io_error("write the deletion of an operation")),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                Err(store_error(StoreError::NotFound))
            }
            Err(error) => Err(io_error("write the deletion of an operation")(error)),
        }
    }

    fn files(&self) -> RunFiles {
        RunFiles {
            dir: self.dir.clone(),
        }
    }

    /// The ledger of a bound operation, oldest first (empty for one without a line yet).
    pub fn ledger(&self, operation_id: &str) -> Result<Vec<LedgerRow>, TradingError> {
        let path = self.dir.join(operation_id).join(LEDGER);
        // Only a file that is not there is an empty ledger (`ndjson::read` says so): `path.exists()` is false for a file that
        // cannot be looked at (a refused permission) too, and a ledger read as empty is proposed into again.
        ndjson::read(&path).map_err(|_| corrupt(operation_id))
    }

    /// Adds the proposals of `decision_day` to the ledger, once: a day that has a line
    /// already is left as it is (the night's advance runs again without proposing twice).
    /// The lines of a day are written by one write; where a stop still left only the first
    /// of them (the day's lines are the ledger's last, all proposals, and in order the first
    /// of `proposals`), the rest are added. Gives the lines added.
    pub fn propose(
        &self,
        operation_id: &str,
        decision_day: &str,
        proposals: &[BoundProposal],
        at: &str,
    ) -> Result<usize, TradingError> {
        let rows = self.ledger(operation_id)?;
        let written = rows
            .iter()
            .filter(|r| r.decision_day == decision_day)
            .count();
        let rest = if written == 0 {
            proposals
        } else {
            let last = &rows[rows.len().saturating_sub(written)..];
            let cut_short = written < proposals.len()
                && last.iter().zip(proposals).all(|(row, proposal)| {
                    row.decision_day == decision_day
                        && row.kind == LedgerKind::Proposed
                        && row.client_id == proposal.client_id
                });
            if !cut_short {
                return Ok(0);
            }
            &proposals[written..]
        };
        let path = self.dir.join(operation_id).join(LEDGER);
        let first = rows.last().map_or(0, |r| r.n) + 1;
        let lines: Vec<LedgerRow> = (first..)
            .zip(rest)
            .map(|(n, proposal)| LedgerRow {
                n,
                at: at.to_owned(),
                kind: LedgerKind::Proposed,
                decision_day: decision_day.to_owned(),
                client_id: proposal.client_id.clone(),
                instrument_id: proposal.instrument_id.clone(),
                side: proposal.side,
                quantity: proposal.quantity,
                computed_quantity: proposal.computed_quantity,
                reference_price: proposal.reference_price,
                rank: proposal.rank,
                note: Some(proposal.note),
                price: None,
                fee: None,
                reason: None,
            })
            .collect();
        if !lines.is_empty() {
            ndjson::append_all(&path, &lines).map_err(io_error("write the ledger"))?;
        }
        Ok(lines.len())
    }

    /// Writes a person's choice for the BUY `client_id` proposed for the next open: held
    /// over, passed on, or back to being sent. Only a BUY of the ledger's latest decision
    /// day that has not been handed to the provider takes one; the choice is a new line (the
    /// state of an order is its last line) and the lines before stay.
    pub fn choose(
        &self,
        operation_id: &str,
        client_id: &str,
        choice: LedgerChoice,
        at: &str,
    ) -> Result<ChoiceOutcome, TradingError> {
        let rows = self.ledger(operation_id)?;
        let Some(proposal) = rows
            .iter()
            .find(|r| r.client_id == client_id && r.kind == LedgerKind::Proposed)
        else {
            return Ok(ChoiceOutcome::NotFound);
        };
        let latest = rows.iter().map(|r| r.decision_day.as_str()).max();
        if latest != Some(proposal.decision_day.as_str()) {
            return Ok(ChoiceOutcome::NotLatestDay);
        }
        if proposal.side != BoundSide::Buy || proposal.quantity == 0 {
            return Ok(ChoiceOutcome::NotABuy);
        }
        let last = rows
            .iter()
            .rfind(|r| r.client_id == client_id)
            .unwrap_or(proposal);
        if ledger_choice(last).is_none() {
            return Ok(ChoiceOutcome::AlreadySent);
        }
        if ledger_choice(last) == Some(choice) {
            return Ok(ChoiceOutcome::Unchanged);
        }
        let (kind, reason) = match choice {
            LedgerChoice::Send => (LedgerKind::Proposed, None),
            LedgerChoice::HoldOver => (LedgerKind::Skipped, Some(LEDGER_HELD_OVER)),
            LedgerChoice::Pass => (LedgerKind::Skipped, Some(LEDGER_PASSED)),
        };
        let row = LedgerRow {
            n: rows.last().map_or(0, |r| r.n) + 1,
            at: at.to_owned(),
            kind,
            reason: reason.map(str::to_owned),
            ..proposal.clone()
        };
        let path = self.dir.join(operation_id).join(LEDGER);
        ndjson::append(&path, &row).map_err(io_error("write the ledger"))?;
        Ok(ChoiceOutcome::Written)
    }

    /// Adds what became of the order `client_id` to the ledger (handed to the provider,
    /// refused, not sent for `reason`, or unknown): a line that copies its proposal with
    /// `kind` and `reason`. An order already in that state with that reason is left as it
    /// is. Gives whether a line was added; an order the ledger does not have adds none.
    pub fn record(
        &self,
        operation_id: &str,
        client_id: &str,
        kind: LedgerKind,
        reason: Option<&str>,
        at: &str,
    ) -> Result<bool, TradingError> {
        let rows = self.ledger(operation_id)?;
        let Some(proposal) = rows
            .iter()
            .find(|r| r.client_id == client_id && r.kind == LedgerKind::Proposed)
        else {
            return Ok(false);
        };
        let last = rows
            .iter()
            .rfind(|r| r.client_id == client_id)
            .unwrap_or(proposal);
        if last.kind == kind && last.reason.as_deref() == reason {
            return Ok(false);
        }
        let row = LedgerRow {
            n: rows.last().map_or(0, |r| r.n) + 1,
            at: at.to_owned(),
            kind,
            reason: reason.map(str::to_owned),
            ..proposal.clone()
        };
        let path = self.dir.join(operation_id).join(LEDGER);
        ndjson::append(&path, &row).map_err(io_error("write the ledger"))?;
        Ok(true)
    }

    /// Adds the fill of the order `client_id` to the ledger: a line that copies its proposal
    /// with the shares filled, their price and fee. An order has one such line (it is written
    /// once the provider's record of the order has ended), so one already there is left as it
    /// is. Gives whether a line was added.
    pub fn record_fill(
        &self,
        operation_id: &str,
        client_id: &str,
        fill: &LedgerFill,
        reason: Option<&str>,
        at: &str,
    ) -> Result<bool, TradingError> {
        let rows = self.ledger(operation_id)?;
        let Some(proposal) = rows
            .iter()
            .find(|r| r.client_id == client_id && r.kind == LedgerKind::Proposed)
        else {
            return Ok(false);
        };
        if rows
            .iter()
            .any(|r| r.client_id == client_id && r.kind == LedgerKind::Filled)
        {
            return Ok(false);
        }
        let row = LedgerRow {
            n: rows.last().map_or(0, |r| r.n) + 1,
            at: at.to_owned(),
            kind: LedgerKind::Filled,
            quantity: fill.quantity,
            price: Some(fill.price.clone()),
            fee: fill.fee.clone(),
            reason: reason.map(str::to_owned),
            ..proposal.clone()
        };
        let path = self.dir.join(operation_id).join(LEDGER);
        ndjson::append(&path, &row).map_err(io_error("write the ledger"))?;
        Ok(true)
    }

    /// The journal, oldest first (see `TradingStore::journal`).
    pub fn journal(&self, operation_id: &str) -> Result<Vec<JournalEntry>, TradingError> {
        self.files().journal(operation_id)
    }

    /// The days that submit no BUY since a stop of their decision, oldest first.
    pub fn degraded_days(&self, operation_id: &str) -> Result<Vec<DegradedDay>, TradingError> {
        read_degraded(&self.dir.join(operation_id))
    }

    /// The state of the latest advance, when one ended.
    pub fn status(&self, operation_id: &str) -> Result<Option<RunStatus>, TradingError> {
        match fs::read(self.dir.join(operation_id).join(STATUS)) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| corrupt(operation_id)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(io_error("read the status")(error)),
        }
    }

    /// The area of the latest advance.
    pub fn area(&self, operation_id: &str) -> PathBuf {
        self.files().area(operation_id)
    }

    /// The operation's latest computation (its area, the one its proposals are made from:
    /// `propose_next_orders`): its decision day and its holdings; none when it has no area yet.
    pub fn computed_holdings(
        &self,
        operation_id: &str,
    ) -> Option<(Date, Vec<crate::area::OpenHolding>)> {
        let summary = PreviewArea::open(&self.area(operation_id))
            .and_then(|area| area.summary())
            .ok()?;
        let day = Date::parse(summary.decision_end.get(..10)?)?;
        Some((day, summary.open_holdings))
    }

    /// The first recorded day that the latest advance no longer reproduces, if any.
    pub fn restated_now(&self, operation_id: &str) -> Option<Restated> {
        self.files().restated_now(operation_id)
    }

    /// The book as of the latest journal line, with the materials of the effective budget
    /// (the settings as of the day after it); none while nothing is recorded.
    pub fn materials(
        &self,
        operation_id: &str,
    ) -> Result<Option<(Book, EffectiveBudget)>, TradingError> {
        let operation = self.get(operation_id)?;
        let journal = self.journal(operation_id)?;
        let Some(last) = journal.last() else {
            return Ok(None);
        };
        let holdings_value: f64 = last.holdings.iter().map(|h| h.market_value).sum();
        let held_cost: f64 = last
            .holdings
            .iter()
            .map(|h| h.entry_price * h.quantity as f64)
            .sum();
        let settings = operation.settings_as_of(None);
        let budget = settings
            .budget_jpy
            .parse::<f64>()
            .map_err(|_| corrupt(operation_id))?;
        let book = Book {
            day: last.day.clone(),
            cash: last.cash,
            holdings_value,
            equity: last.equity,
        };
        // A virtual account is the operation's own: its buying power is the ledger cash.
        let effective = effective_budget(
            &last.day,
            last.cash,
            held_cost,
            budget,
            settings.reinvest,
            Some(last.cash),
            0.0,
        );
        Ok(Some((book, effective)))
    }
}

/// What a line of an operation's ledger records (`operations/o<n>/ledger.ndjson`,
/// docs/spec/live.md §3): an order proposed for the next open, and what became of it. Lines
/// are only added; the state of an order is its last line.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LedgerKind {
    /// Made after the night's advance from the computation's orders ([`bound_proposals`]).
    Proposed,
    /// Handed to the provider.
    Sent,
    /// Filled (wholly or in part): `quantity`, `price` and `fee` are the fill's.
    Filled,
    /// The day ended without a fill (or the rest of a partial one).
    Unfilled,
    /// The broker refused it.
    Rejected,
    /// Not sent: left out by a person, or the time to send had passed.
    Skipped,
    /// The provider did not answer whether it was placed: asked again, never sent again.
    Unknown,
}

/// One line of the ledger.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct LedgerRow {
    pub n: u64,
    /// UTC, RFC 3339.
    pub at: String,
    pub kind: LedgerKind,
    /// The decision day the order comes from (`YYYY-MM-DD`).
    pub decision_day: String,
    pub client_id: String,
    pub instrument_id: String,
    pub side: BoundSide,
    /// Shares: proposed, sent, or filled by this line.
    pub quantity: u64,
    /// A proposal: the computation's own shares, its estimate of the price, the BUY's place
    /// in the purchase order and why the proposal differs from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computed_quantity: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_price: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<BoundNote>,
    /// A fill: its price and fee, decimal strings in the account's currency.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fee: Option<String>,
    /// The provider's code or a person's reason, where there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// What an order filled in all: the shares, their price and the fee where the provider gives
/// one (decimal strings in the account's currency).
#[derive(Clone, PartialEq, Debug)]
pub struct LedgerFill {
    pub quantity: u64,
    pub price: String,
    pub fee: Option<String>,
}

/// What an operation really holds and its cash, by its ledger alone: the allotment, less
/// what the fills cost, plus what they brought.
#[derive(Clone, PartialEq, Debug, Default, Serialize)]
pub struct LedgerBook {
    pub held: BTreeMap<String, u64>,
    pub cash: f64,
    pub fills: usize,
}

/// The reason of a [`LedgerKind::Skipped`] line a person chose for a BUY: held over (保留:
/// a candidate the next day too) or passed on (見送り: not bought).
pub const LEDGER_HELD_OVER: &str = "HELD_OVER";
pub const LEDGER_PASSED: &str = "PASSED";

/// What a person chose for a BUY proposed for the next open. Nothing chosen is `Send`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LedgerChoice {
    /// Sent as it is.
    Send,
    /// 保留: not sent, a candidate the next day too.
    HoldOver,
    /// 見送り: not bought.
    Pass,
}

/// What became of a choice ([`OperationStore::choose`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChoiceOutcome {
    Written,
    /// The order is in that state already: nothing is written.
    Unchanged,
    NotFound,
    /// The order is of an earlier decision day.
    NotLatestDay,
    /// A SELL, or a BUY that was left out (nothing to send either way).
    NotABuy,
    /// Handed to the provider (or past it): no longer a person's to choose.
    AlreadySent,
}

/// The choice an order's last line stands for; none once it has gone to the provider (or
/// was left unsent for another reason than a person's choice).
pub fn ledger_choice(last: &LedgerRow) -> Option<LedgerChoice> {
    match (last.kind, last.reason.as_deref()) {
        (LedgerKind::Proposed, _) => Some(LedgerChoice::Send),
        (LedgerKind::Skipped, Some(LEDGER_HELD_OVER)) => Some(LedgerChoice::HoldOver),
        (LedgerKind::Skipped, Some(LEDGER_PASSED)) => Some(LedgerChoice::Pass),
        _ => None,
    }
}

/// The instruments whose BUY a person held over on the ledger's latest decision day.
pub fn ledger_held_over(rows: &[LedgerRow]) -> Vec<String> {
    let Some(day) = rows.iter().map(|r| r.decision_day.as_str()).max() else {
        return Vec::new();
    };
    // The state of an order is its last line: a choice taken back is not one.
    let mut last: BTreeMap<&str, &LedgerRow> = BTreeMap::new();
    for row in rows.iter().filter(|r| r.decision_day == day) {
        last.insert(&row.client_id, row);
    }
    let mut out: Vec<String> = last
        .values()
        .filter(|r| {
            r.kind == LedgerKind::Skipped
                && r.side == BoundSide::Buy
                && r.reason.as_deref() == Some(LEDGER_HELD_OVER)
        })
        .map(|r| r.instrument_id.clone())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Folds the ledger's fills from `allotment` (yen), the shares as the fills say. The shares a
/// split or a consolidation changes are converted by [`ledger_book_converted`].
pub fn ledger_book(rows: &[LedgerRow], allotment: f64) -> LedgerBook {
    crate::ledger_convert::ledger_book_converted(
        rows,
        allotment,
        &crate::ledger_convert::LedgerConversions::none(),
    )
}

/// An instrument the ledger of fills holds more of than the computation (a SELL that did not
/// fill, a holding a re-run no longer has). Display only.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct LedgerOver {
    pub instrument_id: String,
    pub held_quantity: u64,
    /// 0 when the computation does not hold it.
    pub computed_quantity: u64,
}

/// The instruments `rows` (a ledger) hold more shares of than `holdings` (a computation), by
/// instrument: the ledger's shares converted by `conversions` across the splits and
/// consolidations, as the computation converts its own ([`crate::ledger_book_converted`], the
/// same the proposals are made with).
pub fn ledger_over(
    rows: &[LedgerRow],
    holdings: &[crate::area::OpenHolding],
    conversions: &crate::LedgerConversions,
) -> Vec<LedgerOver> {
    let mut computed: BTreeMap<&str, u64> = BTreeMap::new();
    for h in holdings {
        *computed.entry(h.instrument_id.as_str()).or_default() += h.quantity;
    }
    crate::ledger_book_converted(rows, 0.0, conversions)
        .held
        .into_iter()
        .filter_map(|(instrument_id, held)| {
            let computed_quantity = computed.get(instrument_id.as_str()).copied().unwrap_or(0);
            (held > computed_quantity).then_some(LedgerOver {
                instrument_id,
                held_quantity: held,
                computed_quantity,
            })
        })
        .collect()
}

/// Advances `operation_id` to the view's last observation day, as `trading::advance` does
/// for a Trading (the same function over the operation's own journal and area).
pub fn advance_operation(
    view: &View,
    data_root: &Path,
    operation_id: &str,
    build_id: &str,
    now: &str,
) -> Result<Advance, TradingError> {
    panic_if_injected(data_root, operation_id, PanicAt::BeforeAdvance);
    let store = OperationStore::new(data_root);
    let operation = store.get(operation_id)?;
    let degrader = OperationDegrader {
        dir: store.dir.join(operation_id),
    };
    let advance = advance_run(
        view,
        data_root,
        &store.files(),
        &operation.definition,
        &|missing, library| plan_versions(&store, library, operation_id, missing, build_id, now),
        &|| Ok(store.get(operation_id)?.stopped_at.is_some()),
        Some(&degrader),
        build_id,
        now,
    )?;
    if operation.definition.account.kind == AccountKind::Bound
        && matches!(advance.outcome, "RECORDED" | "UP_TO_DATE")
    {
        // The day is recorded but its orders may not be written: that is a stop of the advance
        // as well (its state says so; a morning without the exit proposals of the held
        // instruments is otherwise told by nothing). A later advance that gets through puts
        // the state right.
        let proposed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            panic_if_injected(data_root, operation_id, PanicAt::ProposeOrders);
            propose_next_orders(view, &store, &operation, now)
        }))
        .unwrap_or_else(|payload| {
            Err(TradingError {
                code: ADVANCE_INTERNAL,
                message: format!(
                    "注文案を作る途中で内部エラーが起きました（{}）",
                    panic_words(payload.as_ref())
                ),
            })
        });
        if let Err(error) = proposed {
            let _ = store.note_failed(operation_id, &error, build_id, now);
            return Err(error);
        }
    }
    Ok(advance)
}

/// After the advance of a bound operation: the orders its computation gives for the next
/// open, corrected by what its ledger really holds, added to the ledger as proposals (once a
/// decision day). The account's buying power is not known here (it is read when the orders
/// are sent), so only the operation's own cash limits the BUYs at this step.
fn propose_next_orders(
    view: &View,
    store: &OperationStore,
    operation: &Operation,
    now: &str,
) -> Result<(), TradingError> {
    let id = &operation.definition.operation_id;
    let Ok(summary) = PreviewArea::open(&store.area(id)).and_then(|area| area.summary()) else {
        return Ok(());
    };
    let Some(decision_day) = summary.decision_end.get(..10) else {
        return Ok(());
    };
    let allotment = operation
        .definition
        .account
        .initial_cash
        .parse::<f64>()
        .map_err(|_| corrupt(id))?;
    let rows = store.ledger(id)?;
    // The shares the ledger holds, in the units of the night's close: converted by every split
    // and consolidation the Data Plane stores up to the decision day (not by the next open's, which
    // is not known yet: an order for a day of a conversion is in the units before it).
    let conversions = Date::parse(decision_day)
        .map_or_else(crate::ledger_convert::LedgerConversions::none, |until| {
            crate::ledger_convert::LedgerConversions::read(view, &rows, until)
        });
    let book = crate::ledger_convert::ledger_book_converted(&rows, allotment, &conversions);
    let held_over = ledger_held_over(&rows);
    let proposals = bound_proposals(&BoundInput {
        held_over: &held_over,
        operation_id: id,
        decision_day,
        orders: &summary.open_orders,
        holdings: &summary.open_holdings,
        held: &book.held,
        operation_cash: book.cash,
        account_power: f64::INFINITY,
    });
    store.propose(id, decision_day, &proposals.orders, now)?;
    Ok(())
}

/// The versions and parameter values `operation_id` runs, each from the judgment day it is
/// used on. An operation that follows its Strategy first decides the version of each day it is
/// about to record (`missing`, oldest first; [`crate::follow::version_for_day`]): a day whose
/// version differs from the one in force gets a row in `versions.ndjson` before the day is run,
/// a `follow` row when the version can be switched to and a `fallback` row (the version in
/// force goes on) when it cannot. A version that cannot run is not written again for the same
/// version and cause. The parameters a followed version newly declares are given their
/// declared defaults, written to the settings history on that day (before the version row).
fn plan_versions(
    store: &OperationStore,
    library: &qrp_feature::Library,
    operation_id: &str,
    missing: &[Date],
    build_id: &str,
    now: &str,
) -> Result<Vec<Segment>, TradingError> {
    let mut operation = store.get(operation_id)?;
    let (fills, rows) = follow_rows(store, library, &operation, missing, build_id, now)?;
    if !fills.is_empty() || !rows.is_empty() {
        store.append_settings(operation_id, fills, now)?;
        store.append_versions(operation_id, rows)?;
        operation = store.get(operation_id)?;
    }
    segments(&operation)
}

/// The runs of days of one version under one set of parameter values, oldest first: a new one
/// begins at the operation's first day, at every row of `versions.ndjson` and at every change
/// of the parameters; days between changes that leave both as they were are not split.
fn segments(operation: &Operation) -> Result<Vec<Segment>, TradingError> {
    let id = &operation.definition.operation_id;
    let first = Date::parse(&operation.definition.from).ok_or_else(|| corrupt(id))?;
    let mut starts: Vec<Date> = vec![first];
    for row in &operation.versions {
        starts.push(Date::parse(&row.from).ok_or_else(|| corrupt(id))?);
    }
    for change in &operation.history {
        if change.changes.contains_key("parameters") {
            starts.push(Date::parse(&change.effective_from).ok_or_else(|| corrupt(id))?);
        }
    }
    starts.retain(|day| *day >= first);
    starts.sort();
    starts.dedup();
    let mut out: Vec<Segment> = Vec::with_capacity(starts.len());
    for day in starts {
        let text = day.to_string();
        let version = operation.version_on(&text);
        let values = parameter_values(&operation.settings_as_of(Some(&text)).parameters)
            .ok_or_else(|| corrupt(id))?;
        if out
            .last()
            .is_some_and(|last| last.version == version && last.values == values)
        {
            continue;
        }
        out.push(Segment {
            from: day,
            version,
            values,
        });
    }
    Ok(out)
}

/// The declared defaults a followed version gives its newly declared parameters.
type Defaults = Vec<(String, ParamValue)>;

/// Defaults to write to the settings history: the day they begin and `{name: value}`.
type Fills = Vec<(String, Map<String, Value>)>;

/// The rows an operation that follows its Strategy adds for the days it is about to record:
/// the settings changes that give the new parameters their defaults, and the version rows.
fn follow_rows(
    store: &OperationStore,
    library: &qrp_feature::Library,
    operation: &Operation,
    missing: &[Date],
    build_id: &str,
    now: &str,
) -> Result<(Fills, Vec<VersionRow>), TradingError> {
    let id = &operation.definition.operation_id;
    let mut following = missing
        .iter()
        .filter(|day| operation.settings_as_of(Some(&day.to_string())).follow)
        .peekable();
    if following.peek().is_none() {
        return Ok((Vec::new(), Vec::new()));
    }
    let strategy_id = &operation.definition.strategy_id;
    let strategies = StrategyStore::new(&store.data_root);
    let saved = strategies.saved_times(strategy_id).map_err(store_error)?;
    let history = operation.version_history();
    let mut in_force = operation.version_in_force();
    // The last row, when it is a fallback: the version it waits for and why.
    let mut waiting = history
        .last()
        .filter(|row| row.source == "fallback")
        .and_then(|row| Some((row.wanted_version?, row.code.clone()?)));
    // The verdict on the version asked for last, while the version in force stays the same.
    let mut verdict: Option<(u32, Result<Defaults, NotRunnable>)> = None;
    // The defaults given so far in this call, by the day they begin.
    let mut fills: Fills = Vec::new();
    let mut rows = Vec::new();
    for day in following {
        let Some(wanted) = version_for_day(&saved, *day) else {
            continue;
        };
        if wanted <= in_force {
            continue;
        }
        if verdict
            .as_ref()
            .is_none_or(|(version, _)| *version != wanted)
        {
            let mut held = operation.settings_as_of(Some(&day.to_string())).parameters;
            for (_, given) in &fills {
                for (name, value) in given {
                    held.insert(name.clone(), value.clone());
                }
            }
            let held = parameter_values(&held).ok_or_else(|| corrupt(id))?;
            verdict = Some((
                wanted,
                check_version(&strategies, library, strategy_id, in_force, wanted, &held),
            ));
        }
        let saved_at = saved
            .iter()
            .find(|(v, _)| *v == wanted)
            .map(|(_, t)| t.clone());
        let row = |source: &str, version, wanted_version, code, message| VersionRow {
            n: 0,
            from: day.to_string(),
            version,
            source: source.into(),
            saved_at: saved_at.clone(),
            wanted_version,
            code,
            message,
            at: now.to_owned(),
            build_id: build_id.to_owned(),
        };
        match &verdict.as_ref().expect("set above").1 {
            Ok(filled) => {
                if !filled.is_empty() {
                    fills.push((
                        day.to_string(),
                        filled
                            .iter()
                            .map(|(name, value)| (name.clone(), json_value(*value)))
                            .collect(),
                    ));
                }
                rows.push(row("follow", wanted, None, None, None));
                in_force = wanted;
                waiting = None;
                verdict = None;
            }
            Err(why) => {
                if waiting.as_ref() != Some(&(wanted, why.code.to_owned())) {
                    rows.push(row(
                        "fallback",
                        in_force,
                        Some(wanted),
                        Some(why.code.to_owned()),
                        Some(why.message.clone()),
                    ));
                    waiting = Some((wanted, why.code.to_owned()));
                }
            }
        }
    }
    Ok((fills, rows))
}

/// A parameter value as the settings history writes it.
fn json_value(value: ParamValue) -> Value {
    match value {
        ParamValue::Bool(b) => Value::Bool(b),
        ParamValue::Int(i) => Value::from(i),
        ParamValue::Number(n) => Value::from(n),
    }
}

/// A day on which an operation's decision stopped and which then submits no BUY: the line
/// of `degraded.ndjson`, appended once and never changed. The days are the input of every
/// later run of the operation, whole-period runs included.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct DegradedDay {
    /// The observation day (`YYYY-MM-DD`).
    pub day: String,
    /// The stop that made it so.
    pub code: String,
    pub message: String,
    /// UTC, RFC 3339, with the build.
    pub recorded_at: String,
    pub build_id: String,
}

/// The state of the latest advance of an operation (`status.json`, replaced whole by every
/// advance): where it stopped, when it did.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct RunStatus {
    /// `ok` when the advance reached the last day, `stopped` when it did not.
    pub state: String,
    /// When the advance ended (UTC, RFC 3339), with the build.
    pub at: String,
    pub build_id: String,
    /// The last day of the journal.
    pub last_success_day: Option<String>,
    pub error: Option<StopRecord>,
}

/// Why an advance stopped.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct StopRecord {
    pub code: String,
    pub message: String,
    /// The observation day whose day loop stopped, when it was one.
    pub session: Option<String>,
    /// Whether the stop was in that day's decision (a stop of the open, the close or the
    /// valuation is not one a day without BUYs passes).
    pub in_decision: bool,
}

struct OperationDegrader {
    dir: PathBuf,
}

impl Degrader for OperationDegrader {
    fn days(&self) -> Result<Vec<Date>, TradingError> {
        let lines: Vec<DegradedDay> = read_degraded(&self.dir)?;
        lines
            .iter()
            .map(|d| Date::parse(&d.day).ok_or_else(|| corrupt(&d.day)))
            .collect()
    }

    fn record(
        &self,
        day: Date,
        error: &PreviewError,
        build_id: &str,
        now: &str,
    ) -> Result<(), TradingError> {
        let line = DegradedDay {
            day: day.to_string(),
            code: error.code.to_owned(),
            message: error.message.clone(),
            recorded_at: now.to_owned(),
            build_id: build_id.to_owned(),
        };
        ndjson::append(&self.dir.join(DEGRADED), &line).map_err(io_error("write the degraded days"))
    }

    fn note(
        &self,
        stop: Option<&RunStop>,
        last_success: Option<Date>,
        build_id: &str,
        now: &str,
    ) -> Result<(), TradingError> {
        let status = RunStatus {
            state: if stop.is_some() { "stopped" } else { "ok" }.into(),
            at: now.to_owned(),
            build_id: build_id.to_owned(),
            last_success_day: last_success.map(|d| d.to_string()),
            error: stop.map(|s| StopRecord {
                code: s.code.to_owned(),
                message: s.message.clone(),
                session: s.session.map(|d| d.to_string()),
                in_decision: s.in_decision,
            }),
        };
        let bytes = serde_json::to_vec(&status).map_err(|e| TradingError {
            code: "OPERATION_STORE_UNAVAILABLE",
            message: e.to_string(),
        })?;
        // Written whole beside the file and renamed over it, so that a reader never sees half.
        let (path, tmp) = (self.dir.join(STATUS), self.dir.join("status.json.tmp"));
        let mut file = File::create(&tmp).map_err(io_error("write the status"))?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(io_error("write the status"))?;
        fs::rename(&tmp, &path).map_err(io_error("write the status"))
    }
}

fn read_degraded(dir: &Path) -> Result<Vec<DegradedDay>, TradingError> {
    ndjson::read(&dir.join(DEGRADED)).map_err(|error| match error {
        ndjson::ReadError::Io(error) => io_error("read the degraded days")(error),
        ndjson::ReadError::Corrupt => corrupt(&dir.display().to_string()),
    })
}

fn pair(before: Value, after: Value) -> Value {
    Value::Array(vec![before, after])
}

fn io_error(what: &str) -> impl FnOnce(io::Error) -> TradingError + '_ {
    move |error| TradingError {
        code: "OPERATION_STORE_UNAVAILABLE",
        message: format!("{what}: {error}"),
    }
}

fn corrupt(operation_id: &str) -> TradingError {
    TradingError {
        code: "OPERATION_STORE_UNAVAILABLE",
        message: format!("{operation_id} の定義を読めません"),
    }
}

fn store_error(error: StoreError) -> TradingError {
    match error {
        StoreError::NotFound => TradingError {
            code: "OPERATION_NOT_FOUND",
            message: "指定した運用はありません".into(),
        },
        other => TradingError {
            code: "OPERATION_STORE_UNAVAILABLE",
            message: other.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What an operation may spend never exceeds any of its limits: for amounts made at
    /// random, the effective budget is at most the ledger's cash, at most the account's
    /// buying power less the orders before it, and, when the profit is not reinvested, at
    /// most the budget less the cost held. It is one of those limits (never a number of its
    /// own), and `smaller_side` names the side it came from.
    #[test]
    fn the_effective_budget_is_within_every_limit_for_amounts_made_at_random() {
        let mut state = 0x0b0d_9e70_u64;
        let mut next = || {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        };
        for _ in 0..20_000 {
            // Whole yen up to 2,000,000, equal amounts now and then; a loss can leave the
            // cash below the budget, and a cost held above it.
            let mut yen = || {
                let (steps, some, small, any) =
                    (next() % 21, next() % 3, next() % 100_000, next() % 2);
                steps as f64 * 100_000.0 * f64::from(some != 0) + small as f64 * f64::from(any == 0)
            };
            let (cash, held, budget, earlier) = (yen(), yen(), yen(), yen() / 4.0);
            let account = Some(yen());
            let (reinvest, known) = (next() % 2 == 0, next() % 4 != 0);
            let account = account.filter(|_| known);
            let b = effective_budget("d", cash, held, budget, reinvest, account, earlier);
            assert!(b.effective <= cash, "{b:?}");
            if !reinvest {
                assert!(b.effective <= budget - held, "{b:?}");
            }
            let mut limits = vec![cash];
            if !reinvest {
                limits.push(budget - held);
            }
            match account {
                Some(account) => {
                    assert!(b.effective <= account - earlier, "{b:?}");
                    limits.push(account - earlier);
                    let side = match b.smaller_side {
                        "operation" => b.usable < account - earlier,
                        "account" => b.usable > account - earlier,
                        "equal" => b.usable == account - earlier,
                        _ => false,
                    };
                    assert!(side, "{b:?}");
                }
                None => assert_eq!(b.smaller_side, "unknown"),
            }
            assert!(limits.contains(&b.effective), "{b:?}");
        }
    }

    #[test]
    fn the_effective_budget_is_the_smaller_side_of_the_usable_and_the_account() {
        // Reinvested: the ledger cash is usable.
        let b = effective_budget(
            "2026-11-12",
            412_000.0,
            100_000.0,
            300_000.0,
            true,
            Some(412_000.0),
            0.0,
        );
        assert_eq!(b.usable, 412_000.0);
        assert_eq!((b.effective, b.smaller_side), (412_000.0, "equal"));
        // Not reinvested: the cash is capped by the budget less the cost held.
        let b = effective_budget(
            "d",
            412_000.0,
            100_000.0,
            300_000.0,
            false,
            Some(412_000.0),
            0.0,
        );
        assert_eq!(b.usable, 200_000.0);
        assert_eq!((b.effective, b.smaller_side), (200_000.0, "operation"));
        // An account with less than the operation could use, after the operations before it.
        let b = effective_budget(
            "d",
            412_000.0,
            0.0,
            300_000.0,
            true,
            Some(500_000.0),
            200_000.0,
        );
        assert_eq!((b.effective, b.smaller_side), (300_000.0, "account"));
        // No known buying power: the usable amount, side unknown.
        let b = effective_budget("d", 412_000.0, 0.0, 300_000.0, true, None, 0.0);
        assert_eq!((b.effective, b.smaller_side), (412_000.0, "unknown"));
    }

    fn definition(id: &str) -> OperationDefinition {
        OperationDefinition {
            operation_id: id.to_owned(),
            name: None,
            strategy_id: "s1".into(),
            version: 1,
            parameters: Map::new(),
            from: "2026-10-01".into(),
            account: OperationAccount {
                kind: AccountKind::Virtual,
                account_id: None,
                initial_cash: "300000".into(),
            },
            commission_rate: 0.0,
            slippage_bps: 0.0,
            provider: Provider::default(),
            settings: SettingsRecord {
                target_gross_budget_jpy: 10_000_000,
                minimum_purchasable_lots: 1,
                withholding_tax: false,
                budget_follows_cash: false,
                max_positions: None,
                add_buy: None,
                reserve_ratio: None,
                position_budget: None,
                account_spec: None,
            },
            budget_jpy: "300000".into(),
            reinvest: true,
            priority: 1,
            created_at: "2026-11-12T00:00:00Z".into(),
        }
    }

    #[test]
    fn settings_changes_apply_from_their_day_and_are_only_appended() {
        let root = tempfile::tempdir().unwrap();
        let store = OperationStore::new(root.path());
        let id = store.create(definition).unwrap().operation_id;
        assert_eq!(id, "o1");
        let first = store
            .change_settings(
                &id,
                &SettingsRequest {
                    priority: Some(2),
                    memo: Some("並びを変える".into()),
                    ..Default::default()
                },
                "2026-11-12T09:00:00Z",
                "2026-11-13",
            )
            .unwrap();
        assert_eq!(first.history.len(), 1);
        assert_eq!(first.history[0].n, 2);
        assert_eq!(
            first.history[0].changes["priority"],
            serde_json::json!([1, 2])
        );
        // Not yet in force on the day before, in force from its day.
        assert_eq!(first.settings_as_of(Some("2026-11-12")).priority, 1);
        assert_eq!(first.settings_as_of(Some("2026-11-12")).settings_version, 1);
        assert_eq!(first.settings_as_of(Some("2026-11-13")).priority, 2);
        assert_eq!(first.settings_as_of(None).settings_version, 2);
        // A request that changes nothing appends nothing.
        let same = store
            .change_settings(
                &id,
                &SettingsRequest {
                    priority: Some(2),
                    budget_jpy: Some("300000".into()),
                    reinvest: Some(true),
                    batch_enabled: Some(true),
                    parameters: None,
                    follow: None,
                    memo: None,
                },
                "2026-11-12T10:00:00Z",
                "2026-11-13",
            )
            .unwrap();
        assert_eq!(same.history.len(), 1);
    }

    #[test]
    fn the_limit_of_the_versions_is_copied_once_and_a_disagreement_writes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let store = OperationStore::new(root.path());
        let a = store.create(definition).unwrap().operation_id;
        let b = store.create(definition).unwrap().operation_id;
        let mut slots = std::collections::HashMap::new();
        slots.insert(("s1".to_owned(), 1), 5);
        // Check only: reports, writes nothing.
        let check = store.copy_slots(&slots, false).unwrap();
        assert_eq!(check.runs, 2);
        assert_eq!(check.copied.len(), 2);
        assert_eq!(
            store.get(&a).unwrap().definition.settings.max_positions,
            None
        );
        assert!(!root.path().join("operations/slots_copied.ndjson").exists());
        // Written: both hold the limit, the record has one line each.
        let done = store.copy_slots(&slots, true).unwrap();
        assert_eq!(done.copied.len(), 2);
        for id in [&a, &b] {
            assert_eq!(
                store.get(id).unwrap().definition.settings.max_positions,
                Some(5)
            );
        }
        let record =
            std::fs::read_to_string(root.path().join("operations/slots_copied.ndjson")).unwrap();
        assert_eq!(record.lines().count(), 2);
        // Again: nothing changes.
        let again = store.copy_slots(&slots, true).unwrap();
        assert_eq!((again.copied.len(), again.already), (0, 2));
        // A version with another limit: reported, and the operation is not touched.
        slots.insert(("s1".to_owned(), 1), 7);
        let clash = store.copy_slots(&slots, true).unwrap();
        assert_eq!(clash.conflicts.len(), 2);
        assert_eq!(
            store.get(&a).unwrap().definition.settings.max_positions,
            Some(5)
        );
    }

    #[test]
    fn the_budget_and_the_reinvestment_cannot_change_yet_and_nothing_is_written() {
        let root = tempfile::tempdir().unwrap();
        let store = OperationStore::new(root.path());
        let id = store.create(definition).unwrap().operation_id;
        for request in [
            SettingsRequest {
                budget_jpy: Some("500000".into()),
                priority: Some(3),
                ..Default::default()
            },
            SettingsRequest {
                reinvest: Some(false),
                priority: Some(3),
                ..Default::default()
            },
        ] {
            let error = store
                .change_settings(&id, &request, "2026-11-12T09:00:00Z", "2026-11-13")
                .unwrap_err();
            assert_eq!(error.code, "OPERATION_SETTING_NOT_SUPPORTED");
        }
        assert!(store.history(&id).unwrap().is_empty());
        assert!(store.get(&id).unwrap().batch_enabled());
    }

    #[test]
    fn a_stop_is_one_way_and_a_delete_needs_a_stop() {
        let root = tempfile::tempdir().unwrap();
        let store = OperationStore::new(root.path());
        let id = store.create(definition).unwrap().operation_id;
        let error = store.delete(&id, "2026-11-12T09:00:00Z").unwrap_err();
        assert_eq!(error.code, "OPERATION_ACTIVE");
        let stopped = store
            .stop(&id, "2026-11-12T09:00:00Z", "2026-11-13")
            .unwrap();
        assert_eq!(stopped.stopped_at.as_deref(), Some("2026-11-12T09:00:00Z"));
        assert!(!stopped.batch_enabled());
        assert_eq!(
            stopped.history[0].changes["batch_enabled"],
            serde_json::json!([true, false])
        );
        // Stopping again keeps the first time and adds no line.
        let again = store
            .stop(&id, "2026-11-12T11:00:00Z", "2026-11-13")
            .unwrap();
        assert_eq!(again.stopped_at.as_deref(), Some("2026-11-12T09:00:00Z"));
        assert_eq!(again.history.len(), 1);
        let error = store
            .change_settings(
                &id,
                &SettingsRequest {
                    batch_enabled: Some(true),
                    ..Default::default()
                },
                "2026-11-12T12:00:00Z",
                "2026-11-13",
            )
            .unwrap_err();
        assert_eq!(error.code, "CANNOT_RESUME_VIRTUAL");
        store.delete(&id, "2026-11-12T13:00:00Z").unwrap();
        assert_eq!(store.get(&id).unwrap_err().code, "OPERATION_NOT_FOUND");
        assert!(store.list().unwrap().is_empty());
        // The number is not reused; the files stay.
        assert_eq!(store.create(definition).unwrap().operation_id, "o2");
        assert!(root.path().join("operations/o1/1.json").exists());
    }
}
