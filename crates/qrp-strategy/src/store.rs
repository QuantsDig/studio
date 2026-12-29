//! Saved Strategy definitions in the data root (strategy.md §2.1, §6 既定):
//! `strategies/s<n>/<version>.json`, append-only, through [`qrp_data::versions`].

use std::io::Write;
use std::path::{Path, PathBuf};

use qrp_data::versions::{StoreError, VersionStore};
use serde::{Deserialize, Serialize};

use crate::definition::{Definition, Threshold};
use crate::script::{self, Lowered, ScriptDiagnostic, lift};

/// One saved version. The name is the first line of `description`. The Strategy is the
/// `script` (strategy.md §2.2); the limits beside it are the numbers a script does not carry.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct SavedStrategy {
    pub strategy_id: String,
    pub version: u32,
    pub description: String,
    pub script: String,
    /// When it was saved (UTC, RFC 3339).
    pub saved_at: String,
    /// Whether the version was left out of the change history by an overwrite (strategy.md
    /// §6). Not in the file: it is read from the `<version>.hidden` marker.
    #[serde(skip)]
    pub hidden: bool,
}

impl SavedStrategy {
    pub fn name(&self) -> &str {
        self.description.lines().next().unwrap_or_default()
    }

    /// The script lowered (it was checked when saved; a refusal here means the rules of the
    /// script changed since).
    pub fn lowered(&self) -> std::result::Result<Lowered, ScriptDiagnostic> {
        script::lower(&self.script)
    }

    /// The definition the script lowers to.
    pub fn definition(&self) -> std::result::Result<Definition, ScriptDiagnostic> {
        Ok(self.lowered()?.definition())
    }
}

/// A version as it was saved before scripts: the roles one by one. Read only by
/// [`StrategyStore::upgrade`].
#[derive(Clone, Debug, Deserialize)]
struct LegacyStrategy {
    declarations: String,
    filter: Option<String>,
    entry: String,
    exit: String,
    #[serde(default)]
    selection: Option<String>,
    #[serde(default)]
    exit1: Option<String>,
    #[serde(default)]
    exit_signal: Option<String>,
    #[serde(default)]
    exit_threshold: Option<f64>,
    entry_threshold: Threshold,
    #[serde(default)]
    exit1_ratio: Option<f64>,
}

impl LegacyStrategy {
    fn definition(&self) -> Definition {
        Definition {
            declarations: self.declarations.clone(),
            filter: self.filter.clone().filter(|f| !f.trim().is_empty()),
            entry: self.entry.clone(),
            selection: self.selection.clone().filter(|f| !f.trim().is_empty()),
            exit: self.exit.clone(),
            exit_held: None,
            exit1: self.exit1.clone().filter(|f| !f.trim().is_empty()),
            exit_signal: self.exit_signal.clone().filter(|f| !f.trim().is_empty()),
            exit_threshold: self.exit_threshold,
            entry_threshold: self.entry_threshold.clone(),
            exit1_ratio: self.exit1_ratio,
            exit_more_ratios: Vec::new(),
            chart_reads: Vec::new(),
        }
    }
}

/// A Strategy: its versions, oldest first.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct StrategyVersions {
    pub strategy_id: String,
    /// The versions that could be read.
    pub versions: Vec<SavedStrategy>,
    /// The versions that could not be read, kept in the list as such (one of them does not
    /// take the others down). Oldest first.
    pub unreadable: Vec<UnreadableVersion>,
}

/// A saved version whose file cannot be read as a Strategy.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct UnreadableVersion {
    pub version: u32,
    /// `STRATEGY_FORMAT_OUTDATED` for a version saved before scripts (`quantsdig upgrade-strategies`
    /// converts it), else `STRATEGY_VERSION_UNREADABLE`.
    pub code: &'static str,
    pub message: String,
}

type Result<T> = std::result::Result<T, StoreError>;

pub struct StrategyStore {
    store: VersionStore,
    dir: PathBuf,
}

/// The record of the minimum lots that [`StrategyStore::remove_minimum_lots`] took out of the
/// saved versions (append-only, one JSON line per version, in `strategies/`).
pub const REMOVED_MINIMUM_LOTS_FILE: &str = "removed_minimum_lots.ndjson";

/// The record of the holding limits that [`StrategyStore::remove_slots`] took out of the saved
/// versions (append-only, one JSON line per version, in `strategies/`).
pub const REMOVED_SLOTS_FILE: &str = "removed_slots.ndjson";

/// What a value a removed key held is.
#[derive(Clone, Copy)]
enum Kind {
    Integer,
    Number,
}

impl Kind {
    fn accepts(self, value: &serde_json::Value) -> bool {
        match self {
            Kind::Integer => value.is_u64(),
            Kind::Number => value.is_number(),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Integer => "整数",
            Kind::Number => "数",
        }
    }
}

/// Keys a saved version once had, taken out of the files by [`StrategyStore::remove_keys`]
/// (their values go to `file`).
struct Removal {
    keys: &'static [(&'static str, Kind)],
    file: &'static str,
}

const MINIMUM_LOTS: Removal = Removal {
    keys: &[("minimum_purchasable_lots", Kind::Integer)],
    file: REMOVED_MINIMUM_LOTS_FILE,
};

const SLOTS: Removal = Removal {
    keys: &[
        ("max_positions", Kind::Integer),
        ("max_position_ratio", Kind::Number),
    ],
    file: REMOVED_SLOTS_FILE,
};

/// The record of the versions whose `exit(…)` [`StrategyStore::split_exits`] wrote again
/// (append-only, one JSON line per version, in `strategies/`).
pub const EXIT_SPLIT_FILE: &str = "exit_split.ndjson";

/// The record of the versions whose import-line population clause
/// [`StrategyStore::move_clauses_to_universe`] wrote as `universe(…)` (append-only, one JSON
/// line per version, in `strategies/`).
pub const UNIVERSE_CLAUSES_FILE: &str = "universe_clauses.ndjson";

/// The keys a saved version has (the file is rewritten from [`SavedStrategy`], so any other
/// key would be lost).
const SAVED_KEYS: [&str; 5] = [
    "strategy_id",
    "version",
    "description",
    "script",
    "saved_at",
];

impl StrategyStore {
    pub fn new(data_root: &Path) -> StrategyStore {
        StrategyStore {
            store: VersionStore::new(data_root.join("strategies"), 's'),
            dir: data_root.join("strategies"),
        }
    }

    /// Every Strategy that was not deleted, by `strategy_id` number, with every version
    /// (hidden ones included; they carry `hidden`).
    pub fn list(&self) -> Result<Vec<StrategyVersions>> {
        let mut out = Vec::new();
        for strategy_id in self.store.ids()? {
            if self.store.is_deleted(&strategy_id) {
                continue;
            }
            let mut versions = Vec::new();
            let mut unreadable = Vec::new();
            for n in self.store.versions(&strategy_id)? {
                match self.get(&strategy_id, n) {
                    Ok(saved) => versions.push(saved),
                    // Only a file that does not read as a Strategy is told apart; an I/O
                    // error stops the listing as before.
                    Err(StoreError::Corrupt(_)) => {
                        unreadable.push(self.unreadable(&strategy_id, n));
                    }
                    Err(other) => return Err(other),
                }
            }
            if !versions.is_empty() || !unreadable.is_empty() {
                out.push(StrategyVersions {
                    strategy_id,
                    versions,
                    unreadable,
                });
            }
        }
        Ok(out)
    }

    /// Why a version that did not read as a Strategy does not.
    fn unreadable(&self, strategy_id: &str, version: u32) -> UnreadableVersion {
        let raw: Option<serde_json::Value> = self.store.read(strategy_id, version).ok();
        match raw {
            Some(raw) if raw.get("script").is_none() => UnreadableVersion {
                version,
                code: "STRATEGY_FORMAT_OUTDATED",
                message: "スクリプトになる前の形式で保存された版です。`quantsdig upgrade-strategies --check` で変換を確かめ、`quantsdig upgrade-strategies` で新しい形式にします".into(),
            },
            _ => UnreadableVersion {
                version,
                code: "STRATEGY_VERSION_UNREADABLE",
                message: format!("{strategy_id}/{version}.json をStrategyとして読めません"),
            },
        }
    }

    /// One version, or `NotFound`. A deleted Strategy's versions can still be read by id and
    /// version (what a Preview history or a saved result points at stays readable).
    pub fn get(&self, strategy_id: &str, version: u32) -> Result<SavedStrategy> {
        let mut saved: SavedStrategy = self.store.read(strategy_id, version)?;
        if saved.strategy_id != strategy_id || saved.version != version {
            return Err(StoreError::Corrupt(format!("{strategy_id}/{version}.json")));
        }
        saved.hidden = self.store.is_hidden(strategy_id, version);
        Ok(saved)
    }

    /// The versions of a Strategy and when each was saved (UTC, RFC 3339), hidden ones
    /// included, by version number: what the rule that picks an operation's version reads
    /// ([`crate::follow::version_for_day`]).
    pub fn saved_times(&self, strategy_id: &str) -> Result<Vec<(u32, String)>> {
        self.store
            .versions(strategy_id)?
            .into_iter()
            .map(|n| self.get(strategy_id, n).map(|saved| (n, saved.saved_at)))
            .collect()
    }

    /// Whether the Strategy was deleted.
    pub fn is_deleted(&self, strategy_id: &str) -> bool {
        self.store.is_deleted(strategy_id)
    }

    /// Marks a Strategy deleted (nothing is removed from the disk). `NotFound` for an
    /// unknown id; deleting twice is a no-op.
    pub fn delete(&self, strategy_id: &str) -> Result<()> {
        self.store.mark_deleted(strategy_id)
    }

    /// Appends a version: a new Strategy when `strategy_id` is `None`, else the next
    /// version of that Strategy (`NotFound` when it does not exist).
    pub fn save(
        &self,
        strategy_id: Option<&str>,
        description: &str,
        script: &str,
        saved_at: &str,
    ) -> Result<SavedStrategy> {
        if strategy_id.is_some_and(|id| self.store.is_deleted(id)) {
            return Err(StoreError::NotFound);
        }
        self.store.append(strategy_id, |id, version| SavedStrategy {
            strategy_id: id.to_owned(),
            version,
            description: description.to_owned(),
            script: script.to_owned(),
            saved_at: saved_at.to_owned(),
            hidden: false,
        })
    }

    /// Saves the next version of `strategy_id` and leaves `replaces` out of the change history
    /// (an overwrite): the replaced version is marked hidden, not removed, so whatever points
    /// at it by id and version (a Paper, a saved result) still reads it. `replaces` is the
    /// version the edit started from; when it is not the latest, a save came after it that the
    /// editor has not seen, so nothing is saved or hidden (`Changed`).
    pub fn overwrite(
        &self,
        strategy_id: &str,
        replaces: u32,
        description: &str,
        script: &str,
        saved_at: &str,
    ) -> Result<SavedStrategy> {
        if self.store.is_deleted(strategy_id) {
            return Err(StoreError::NotFound);
        }
        let latest = self.store.versions(strategy_id)?.into_iter().max();
        match latest {
            Some(latest) if latest != replaces => return Err(StoreError::Changed(latest)),
            None => return Err(StoreError::NotFound),
            Some(_) => {}
        }
        let saved = self.save(Some(strategy_id), description, script, saved_at)?;
        self.store.hide(strategy_id, replaces)?;
        Ok(saved)
    }

    /// Takes `minimum_purchasable_lots` out of every saved version (the minimum lots are the
    /// operation's, not the Strategy's: strategy.md §2.1); see [`StrategyStore::remove_keys`].
    pub fn remove_minimum_lots(&self, write: bool) -> std::result::Result<KeyRemoval, String> {
        self.remove_keys(&MINIMUM_LOTS, write)
    }

    /// Takes `max_positions` and `max_position_ratio` out of every saved version (the holding
    /// limit is the run's, not the Strategy's, and the cap per instrument is dropped:
    /// strategy.md §2.1); see [`StrategyStore::remove_keys`].
    pub fn remove_slots(&self, write: bool) -> std::result::Result<KeyRemoval, String> {
        self.remove_keys(&SLOTS, write)
    }

    /// The holding limit of every saved version that has one: from the version file while it
    /// still carries `max_positions`, else from the record of the removed values
    /// (`strategies/removed_slots.ndjson`). A version in neither had no limit.
    pub fn slots_by_version(
        &self,
    ) -> std::result::Result<std::collections::HashMap<(String, u32), u32>, String> {
        let mut found = std::collections::HashMap::new();
        let record_path = self.dir.join(REMOVED_SLOTS_FILE);
        if let Ok(text) = std::fs::read_to_string(&record_path) {
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                let row: serde_json::Value = serde_json::from_str(line)
                    .map_err(|e| format!("{}: {e}", record_path.display()))?;
                if let (Some(id), Some(version), Some(n)) = (
                    row["strategy_id"].as_str(),
                    row["version"].as_u64(),
                    row["max_positions"].as_u64(),
                ) {
                    found.insert((id.to_owned(), version as u32), n as u32);
                }
            }
        }
        for strategy_id in self.store.ids().map_err(|e| e.to_string())? {
            for version in self
                .store
                .versions(&strategy_id)
                .map_err(|e| e.to_string())?
            {
                let raw: serde_json::Value = self
                    .store
                    .read(&strategy_id, version)
                    .map_err(|e| format!("{strategy_id}/{version}: {e}"))?;
                if let Some(n) = raw["max_positions"].as_u64() {
                    found.insert((strategy_id.clone(), version), n as u32);
                }
            }
        }
        Ok(found)
    }

    /// Takes the keys of `removal` out of every saved version. Before a file is rewritten the
    /// values it carries are appended to the removal's record in `strategies/` (`strategy_id`,
    /// `version` and each key with a value; a version already in the record is not added
    /// again), so a version can still be run with the values it was saved with. A version is
    /// rewritten only when it equals the file read without those keys, otherwise (a key this
    /// build does not know) nothing is written and the version is reported. With `write`
    /// false only the check is done. Running it again changes nothing. A version saved
    /// before scripts has its values recorded only; [`StrategyStore::upgrade`] converts the
    /// file without the keys.
    fn remove_keys(
        &self,
        removal: &Removal,
        write: bool,
    ) -> std::result::Result<KeyRemoval, String> {
        let mut report = KeyRemoval::default();
        let record_path = self.dir.join(removal.file);
        let mut recorded: Vec<(String, u32)> = Vec::new();
        if let Ok(text) = std::fs::read_to_string(&record_path) {
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                let row: serde_json::Value = serde_json::from_str(line)
                    .map_err(|e| format!("{}: {e}", record_path.display()))?;
                if let (Some(id), Some(version)) =
                    (row["strategy_id"].as_str(), row["version"].as_u64())
                {
                    recorded.push((id.to_owned(), version as u32));
                }
            }
        }
        let mut rewrites: Vec<(String, u32, SavedStrategy)> = Vec::new();
        let mut additions: Vec<String> = Vec::new();
        for strategy_id in self.store.ids().map_err(|e| e.to_string())? {
            report.strategies += 1;
            for version in self
                .store
                .versions(&strategy_id)
                .map_err(|e| e.to_string())?
            {
                let at = |what: &str| format!("{strategy_id}/{version}: {what}");
                let raw: serde_json::Value = self
                    .store
                    .read(&strategy_id, version)
                    .map_err(|e| at(&e.to_string()))?;
                let Some(object) = raw.as_object() else {
                    return Err(at("not an object"));
                };
                if !removal
                    .keys
                    .iter()
                    .any(|(key, _)| object.contains_key(*key))
                {
                    report.already += 1;
                    continue;
                }
                let is_script = raw.get("script").is_some();
                if is_script
                    && let Some(unknown) = object.keys().find(|k| {
                        !removal.keys.iter().any(|(key, _)| key == k)
                            && !SAVED_KEYS.contains(&k.as_str())
                    })
                {
                    return Err(at(&format!("読めない項目 {unknown} があります")));
                }
                let mut row = serde_json::json!({
                    "strategy_id": strategy_id,
                    "version": version,
                });
                let mut has_value = false;
                for (key, kind) in removal.keys {
                    let Some(value) = object.get(*key) else {
                        continue;
                    };
                    match value {
                        serde_json::Value::Null => {}
                        value if kind.accepts(value) => {
                            row[*key] = value.clone();
                            has_value = true;
                        }
                        _ => return Err(at(&format!("{key} が{}ではありません", kind.name()))),
                    }
                }
                if is_script {
                    let saved: SavedStrategy =
                        serde_json::from_value(raw.clone()).map_err(|e| at(&e.to_string()))?;
                    let mut expected = raw.clone();
                    if let Some(o) = expected.as_object_mut() {
                        for (key, _) in removal.keys {
                            o.remove(*key);
                        }
                    }
                    let written = serde_json::to_value(&saved).map_err(|e| at(&e.to_string()))?;
                    if written != expected {
                        return Err(at("書き直した内容が元と違います"));
                    }
                    rewrites.push((strategy_id.clone(), version, saved));
                }
                // (A version saved before scripts only has its values recorded here; the file
                // is converted, and the keys dropped, by `upgrade`.)
                report.carrying += 1;
                if has_value && !recorded.contains(&(strategy_id.clone(), version)) {
                    report.recorded += 1;
                    additions.push(row.to_string());
                }
            }
        }
        if write {
            if !additions.is_empty() {
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&record_path)
                    .map_err(|e| format!("{}: {e}", record_path.display()))?;
                for line in &additions {
                    writeln!(file, "{line}")
                        .map_err(|e| format!("{}: {e}", record_path.display()))?;
                }
                file.sync_all()
                    .map_err(|e| format!("{}: {e}", record_path.display()))?;
            }
            for (strategy_id, version, record) in &rewrites {
                self.store
                    .rewrite(strategy_id, *version, record)
                    .map_err(|e| format!("{strategy_id}/{version}: {e}"))?;
            }
        }
        Ok(report)
    }

    /// Writes again the versions whose `import primary` line carries a population clause
    /// (`markets`, `sectors`, `scales`, `price`; saved before the population was a role of the
    /// script): the clause goes to a `universe(…)` line ([`script::move_clause_to_universe`]).
    /// Before a file is rewritten, a line is appended to `strategies/universe_clauses.ndjson`
    /// (`strategy_id`, `version`, `universe` and the script as it was; a version already in the
    /// record is not added again). The population the written script lowers to is the old
    /// line's, so the results do not change; a version that cannot be written so is refused:
    /// nothing is written. With `write` false only the check is done. Running it again changes
    /// nothing.
    pub fn move_clauses_to_universe(
        &self,
        write: bool,
    ) -> std::result::Result<UniverseClausesReport, String> {
        let mut report = UniverseClausesReport::default();
        let record_path = self.dir.join(UNIVERSE_CLAUSES_FILE);
        let mut recorded: Vec<(String, u32)> = Vec::new();
        if let Ok(text) = std::fs::read_to_string(&record_path) {
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                let row: serde_json::Value = serde_json::from_str(line)
                    .map_err(|e| format!("{}: {e}", record_path.display()))?;
                if let (Some(id), Some(version)) =
                    (row["strategy_id"].as_str(), row["version"].as_u64())
                {
                    recorded.push((id.to_owned(), version as u32));
                }
            }
        }
        let mut rewrites: Vec<(String, u32, SavedStrategy, String)> = Vec::new();
        for strategy_id in self.store.ids().map_err(|e| e.to_string())? {
            report.strategies += 1;
            for version in self
                .store
                .versions(&strategy_id)
                .map_err(|e| e.to_string())?
            {
                let at = |what: &str| format!("{strategy_id}/{version}: {what}");
                let raw: serde_json::Value = self
                    .store
                    .read(&strategy_id, version)
                    .map_err(|e| at(&e.to_string()))?;
                let Some(text) = raw.get("script").and_then(|s| s.as_str()) else {
                    report.before_scripts += 1;
                    continue;
                };
                let moved = script::move_clause_to_universe(text)
                    .map_err(|d| at(&format!("{} {}", d.code, d.message)))?;
                let Some(moved) = moved else {
                    report.already += 1;
                    continue;
                };
                let mut saved: SavedStrategy =
                    serde_json::from_value(raw.clone()).map_err(|e| at(&e.to_string()))?;
                let mut expected = raw.clone();
                expected["script"] = serde_json::json!(moved.script);
                saved.script = moved.script.clone();
                let written = serde_json::to_value(&saved).map_err(|e| at(&e.to_string()))?;
                if written != expected {
                    return Err(at("書き直した内容が元と違います"));
                }
                report.converted += 1;
                let line = (!recorded.contains(&(strategy_id.clone(), version))).then(|| {
                    serde_json::json!({
                        "strategy_id": strategy_id,
                        "version": version,
                        "universe": moved.universe,
                        "script_before": text,
                    })
                    .to_string()
                });
                report.versions.push((strategy_id.clone(), version));
                rewrites.push((
                    strategy_id.clone(),
                    version,
                    saved,
                    line.unwrap_or_default(),
                ));
            }
        }
        if write {
            // One version at a time: its line in the record, then its file. A version in the
            // record whose file still has the old script was interrupted; running again
            // writes it (the record is not added to twice).
            let mut file = None;
            for (strategy_id, version, record, line) in &rewrites {
                if !line.is_empty() {
                    if file.is_none() {
                        file = Some(
                            std::fs::OpenOptions::new()
                                .create(true)
                                .append(true)
                                .open(&record_path)
                                .map_err(|e| format!("{}: {e}", record_path.display()))?,
                        );
                    }
                    let out = file.as_mut().expect("opened");
                    writeln!(out, "{line}")
                        .map_err(|e| format!("{}: {e}", record_path.display()))?;
                    out.sync_all()
                        .map_err(|e| format!("{}: {e}", record_path.display()))?;
                }
                self.store
                    .rewrite(strategy_id, *version, record)
                    .map_err(|e| format!("{strategy_id}/{version}: {e}"))?;
            }
        }
        Ok(report)
    }

    /// Writes again the versions whose `exit(…)` reads the position (saved before the Exit was
    /// split in two: strategy.md §4.5): the terms that read the position go to `exit_held(…)`,
    /// the others stay in `exit(…)` ([`script::split_exit`]). Before a file is rewritten, a
    /// line is appended to `strategies/exit_split.ndjson` (`strategy_id`, `version`,
    /// `changes_results`, `held`, `market`, `signal`, `comments_lost` and the script as it was;
    /// a version already in the record is not added again). `changes_results` says whether
    /// the version's results may differ from before: an Exit that read the position never
    /// stopped a buy, and the terms of the market that stay in `exit(…)` do. A version that
    /// cannot be written again as it was (the lowered definitions differ in anything but the
    /// Exit's terms) is refused: nothing is written and the version is reported. With `write`
    /// false only the check is done. Running it again changes nothing.
    pub fn split_exits(&self, write: bool) -> std::result::Result<ExitSplitReport, String> {
        let mut report = ExitSplitReport::default();
        let record_path = self.dir.join(EXIT_SPLIT_FILE);
        let mut recorded: Vec<(String, u32)> = Vec::new();
        if let Ok(text) = std::fs::read_to_string(&record_path) {
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                let row: serde_json::Value = serde_json::from_str(line)
                    .map_err(|e| format!("{}: {e}", record_path.display()))?;
                if let (Some(id), Some(version)) =
                    (row["strategy_id"].as_str(), row["version"].as_u64())
                {
                    recorded.push((id.to_owned(), version as u32));
                }
            }
        }
        let mut rewrites: Vec<(String, u32, SavedStrategy)> = Vec::new();
        let mut additions: Vec<(String, u32, String)> = Vec::new();
        for strategy_id in self.store.ids().map_err(|e| e.to_string())? {
            report.strategies += 1;
            for version in self
                .store
                .versions(&strategy_id)
                .map_err(|e| e.to_string())?
            {
                let at = |what: &str| format!("{strategy_id}/{version}: {what}");
                let raw: serde_json::Value = self
                    .store
                    .read(&strategy_id, version)
                    .map_err(|e| at(&e.to_string()))?;
                let Some(text) = raw.get("script").and_then(|s| s.as_str()) else {
                    // Saved before scripts: `upgrade` writes it as a script, already split.
                    report.before_scripts += 1;
                    continue;
                };
                let split = script::split_exit(text)
                    .map_err(|d| at(&format!("{} {}", d.code, d.message)))?;
                let Some(split) = split else {
                    report.already += 1;
                    continue;
                };
                let mut saved: SavedStrategy =
                    serde_json::from_value(raw.clone()).map_err(|e| at(&e.to_string()))?;
                let mut expected = raw.clone();
                expected["script"] = serde_json::json!(split.script);
                saved.script = split.script.clone();
                let written = serde_json::to_value(&saved).map_err(|e| at(&e.to_string()))?;
                if written != expected {
                    return Err(at("書き直した内容が元と違います"));
                }
                report.converted += 1;
                if split.changes_results {
                    report.changes_results.push((strategy_id.clone(), version));
                }
                if split.comments_lost {
                    report.comments_lost.push((strategy_id.clone(), version));
                }
                if !recorded.contains(&(strategy_id.clone(), version)) {
                    additions.push((
                        strategy_id.clone(),
                        version,
                        serde_json::json!({
                            "strategy_id": strategy_id,
                            "version": version,
                            "changes_results": split.changes_results,
                            "held": split.held,
                            "market": split.market,
                            "signal": split.signal,
                            "comments_lost": split.comments_lost,
                            "script_before": text,
                        })
                        .to_string(),
                    ));
                }
                rewrites.push((strategy_id.clone(), version, saved));
            }
        }
        if write {
            // One version at a time: its line in the record, then its file. A version in the
            // record whose file still has the old script was interrupted; running again
            // writes it (the record is not added to twice).
            let mut file = None;
            for (strategy_id, version, record) in &rewrites {
                let line = additions
                    .iter()
                    .find(|(id, v, _)| id == strategy_id && v == version)
                    .map(|(_, _, line)| line);
                if let Some(line) = line {
                    if file.is_none() {
                        file = Some(
                            std::fs::OpenOptions::new()
                                .create(true)
                                .append(true)
                                .open(&record_path)
                                .map_err(|e| format!("{}: {e}", record_path.display()))?,
                        );
                    }
                    let out = file.as_mut().expect("opened");
                    writeln!(out, "{line}")
                        .map_err(|e| format!("{}: {e}", record_path.display()))?;
                    out.sync_all()
                        .map_err(|e| format!("{}: {e}", record_path.display()))?;
                }
                self.store
                    .rewrite(strategy_id, *version, record)
                    .map_err(|e| format!("{strategy_id}/{version}: {e}"))?;
            }
        }
        Ok(report)
    }

    /// Converts the versions saved before scripts (the roles one by one) to scripts, in place
    /// (docs/spec/strategy.md §2.2). Each version's roles are lifted to a script and lowered
    /// again; the lowered roles must be the saved ones (the same text up to blanks, the same
    /// numbers) or nothing is written and the first version that differs is reported. With
    /// `write` false only the check is done. Versions that are already scripts are left as
    /// they are, so running it again changes nothing.
    pub fn upgrade(&self, write: bool) -> std::result::Result<StrategyUpgrade, String> {
        let mut report = StrategyUpgrade::default();
        let mut converted: Vec<(String, u32, SavedStrategy)> = Vec::new();
        for strategy_id in self.store.ids().map_err(|e| e.to_string())? {
            report.strategies += 1;
            for version in self
                .store
                .versions(&strategy_id)
                .map_err(|e| e.to_string())?
            {
                let raw: serde_json::Value = self
                    .store
                    .read(&strategy_id, version)
                    .map_err(|e| format!("{strategy_id}/{version}: {e}"))?;
                if raw.get("script").is_some() {
                    report.already += 1;
                    continue;
                }
                let at = |what: &str| format!("{strategy_id}/{version}: {what}");
                let legacy: LegacyStrategy =
                    serde_json::from_value(raw.clone()).map_err(|e| at(&e.to_string()))?;
                let before = legacy.definition();
                let script_text = lift(&before);
                let after = script::lower(&script_text)
                    .map_err(|d| at(&format!("{} {}", d.code, d.message)))?
                    .definition();
                if let Some(what) = differs(&before, &after) {
                    return Err(at(&format!("変換後の{what}が元と違います")));
                }
                let text = |name: &str| raw.get(name).and_then(|v| v.as_str()).unwrap_or_default();
                converted.push((
                    strategy_id.clone(),
                    version,
                    SavedStrategy {
                        strategy_id: strategy_id.clone(),
                        version,
                        description: text("description").to_owned(),
                        script: script_text,
                        saved_at: text("saved_at").to_owned(),
                        hidden: false,
                    },
                ));
                report.converted += 1;
            }
        }
        if write {
            for (strategy_id, version, record) in &converted {
                self.store
                    .rewrite(strategy_id, *version, record)
                    .map_err(|e| format!("{strategy_id}/{version}: {e}"))?;
            }
        }
        Ok(report)
    }
}

/// What [`StrategyStore::remove_minimum_lots`] and [`StrategyStore::remove_slots`] found.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct KeyRemoval {
    pub strategies: usize,
    /// The versions that carried the keys (they are taken out).
    pub carrying: usize,
    /// Of those, the versions whose values were not yet in the record (and were added).
    pub recorded: usize,
    /// The versions that already do not carry it.
    pub already: usize,
}

/// What [`StrategyStore::split_exits`] found.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ExitSplitReport {
    pub strategies: usize,
    /// The versions whose `exit(…)` was (or can be) written again.
    pub converted: usize,
    /// The versions that already lower as they are.
    pub already: usize,
    /// The versions saved before scripts (`upgrade` converts them).
    pub before_scripts: usize,
    /// Of the converted, the versions whose results may change (the Exit's terms of the
    /// market now stop a buy).
    pub changes_results: Vec<(String, u32)>,
    /// Of the converted, the versions that lost a comment written inside `exit(…)`.
    pub comments_lost: Vec<(String, u32)>,
}

/// What [`StrategyStore::move_clauses_to_universe`] found.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct UniverseClausesReport {
    pub strategies: usize,
    /// The versions whose clause was (or can be) written as `universe(…)`.
    pub converted: usize,
    /// The versions without a clause.
    pub already: usize,
    /// The versions saved before scripts (`upgrade` converts them).
    pub before_scripts: usize,
    /// The converted versions, `(strategy_id, version)`.
    pub versions: Vec<(String, u32)>,
}

/// What [`StrategyStore::upgrade`] found.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct StrategyUpgrade {
    pub strategies: usize,
    pub converted: usize,
    pub already: usize,
}

fn blanks_out(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The declarations by kind: the `$parameter` and `import` lines, the `snapshot` lines and the
/// `track` lines, each in order (a script puts them in that order).
fn declaration_groups(text: &str) -> [Vec<String>; 3] {
    let mut groups: [Vec<String>; 3] = Default::default();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let k = if line.starts_with(qrp_dsl::SNAPSHOT) {
            1
        } else if line.starts_with(qrp_dsl::TRACK) {
            2
        } else {
            0
        };
        groups[k].push(blanks_out(line));
    }
    groups
}

/// The first role in which two definitions differ (blanks do not count), if any.
fn differs(a: &Definition, b: &Definition) -> Option<&'static str> {
    let same = |x: &Option<String>, y: &Option<String>| {
        blanks_out(x.as_deref().unwrap_or_default()) == blanks_out(y.as_deref().unwrap_or_default())
    };
    if declaration_groups(&a.declarations) != declaration_groups(&b.declarations) {
        return Some("宣言");
    }
    if !same(&a.filter, &b.filter) {
        return Some("Filter");
    }
    if blanks_out(&a.entry) != blanks_out(&b.entry) {
        return Some("Entry");
    }
    if !a.omits_signal() && a.entry_threshold != b.entry_threshold {
        return Some("閾値");
    }
    if !same(&a.selection, &b.selection) {
        return Some("選別");
    }
    // The terms of an Exit that read the position are the held-only column once lowered.
    let (a_exit, b_exit) = (script::move_held_terms(a), script::move_held_terms(b));
    if blanks_out(&a_exit.exit) != blanks_out(&b_exit.exit)
        || !same(&a_exit.exit_held, &b_exit.exit_held)
    {
        return Some("Exit");
    }
    if !same(&a.exit1, &b.exit1)
        || a.exit1_ratio != b.exit1_ratio
        || a.exit_more_ratios != b.exit_more_ratios
    {
        return Some("exit1");
    }
    if !same(&a.exit_signal, &b.exit_signal) || a.exit_threshold != b.exit_threshold {
        return Some("Exit Signal");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = "import primary jquants.equity.daily as s\nentry(score = linear_score(s.close, 0, 1), threshold = 0.4)\nexit(s.close < 0)\n";

    #[test]
    fn saves_append_versions_and_keep_the_script() {
        let dir = tempfile::tempdir().unwrap();
        let store = StrategyStore::new(dir.path());
        assert!(store.list().unwrap().is_empty());
        let with_parameter = "$th: Number = 0.4\nimport primary jquants.equity.daily as s\nentry(score = linear_score(s.close, 0, 1), threshold = $th)\nexit(s.close < 0)\n";
        let first = store
            .save(None, "名前\n説明", with_parameter, "2026-10-21T00:00:00Z")
            .unwrap();
        assert_eq!((first.strategy_id.as_str(), first.version), ("s1", 1));
        assert_eq!(first.name(), "名前");
        let second = store
            .save(Some("s1"), "名前2", SCRIPT, "2026-10-21T00:00:01Z")
            .unwrap();
        assert_eq!(second.version, 2);
        assert!(matches!(
            store.save(Some("s9"), "x", SCRIPT, "t"),
            Err(StoreError::NotFound)
        ));
        let listed = store.list().unwrap();
        assert_eq!(listed[0].versions.len(), 2);
        assert_eq!(
            listed[0].versions[0].definition().unwrap().entry_threshold,
            Threshold::Parameter("th".into())
        );
        let second = listed[0].versions[1].definition().unwrap();
        assert_eq!(second.entry_threshold, Threshold::Value(0.4));
        let text = std::fs::read_to_string(dir.path().join("strategies/s1/1.json")).unwrap();
        assert!(text.contains("\"script\""), "{text}");
        assert!(!text.contains("max_positions"), "{text}");
    }

    #[test]
    fn an_overwrite_hides_the_version_it_replaces_without_removing_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = StrategyStore::new(dir.path());
        let save =
            |id: Option<&str>, name: &str| store.save(id, name, SCRIPT, "2026-10-29T00:00:00Z");
        save(None, "名前").unwrap();
        let second = store
            .overwrite("s1", 1, "名前2", SCRIPT, "2026-10-29T00:00:01Z")
            .unwrap();
        assert_eq!(second.version, 2);
        assert!(!second.hidden);
        let versions = &store.list().unwrap()[0].versions;
        assert_eq!(
            versions
                .iter()
                .map(|v| (v.version, v.hidden))
                .collect::<Vec<_>>(),
            [(1, true), (2, false)]
        );
        // The replaced version is still read by id and version, and its file is unchanged.
        let replaced = store.get("s1", 1).unwrap();
        assert_eq!((replaced.name(), replaced.hidden), ("名前", true));
        let text = std::fs::read_to_string(dir.path().join("strategies/s1/1.json")).unwrap();
        assert!(!text.contains("hidden"), "{text}");
        assert!(dir.path().join("strategies/s1/1.hidden").is_file());
        // An overwrite of a Strategy that does not exist is refused.
        assert!(matches!(
            store.overwrite("s9", 1, "x", SCRIPT, "t"),
            Err(StoreError::NotFound)
        ));
        // An overwrite of a version that is not the latest saves and hides nothing: another
        // save came after the one the edit started from.
        assert!(matches!(
            store.overwrite("s1", 1, "x", SCRIPT, "t"),
            Err(StoreError::Changed(2))
        ));
        assert_eq!(store.list().unwrap()[0].versions.len(), 2);
        assert!(!store.get("s1", 2).unwrap().hidden);
        store
            .overwrite("s1", 2, "名前3", SCRIPT, "2026-10-29T00:00:02Z")
            .unwrap();
        assert!(store.get("s1", 2).unwrap().hidden);
    }

    #[test]
    fn a_deleted_strategy_leaves_the_list_but_stays_readable_and_is_not_saved_to() {
        let dir = tempfile::tempdir().unwrap();
        let store = StrategyStore::new(dir.path());
        let save =
            |id: Option<&str>, name: &str| store.save(id, name, SCRIPT, "2026-10-29T00:00:00Z");
        save(None, "一つ目").unwrap();
        save(None, "二つ目").unwrap();
        store.delete("s1").unwrap();
        store.delete("s1").unwrap();
        assert!(store.is_deleted("s1"));
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].strategy_id, "s2");
        assert_eq!(store.get("s1", 1).unwrap().name(), "一つ目");
        assert!(matches!(save(Some("s1"), "x"), Err(StoreError::NotFound)));
        assert!(matches!(
            store.overwrite("s1", 1, "x", SCRIPT, "t"),
            Err(StoreError::NotFound)
        ));
        assert!(matches!(store.delete("s9"), Err(StoreError::NotFound)));
        // The id is not taken again.
        assert_eq!(save(None, "三つ目").unwrap().strategy_id, "s3");
    }

    #[test]
    fn the_versions_saved_before_scripts_are_converted_in_place_and_checked() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("strategies/s1");
        std::fs::create_dir_all(&folder).unwrap();
        let legacy = serde_json::json!({
            "strategy_id": "s1", "version": 1, "description": "旧形",
            "declarations": "$th:0.4\nimport primary jquants.equity.daily as s\nsnapshot tp = s.close",
            "filter": "s.volume > 0 &s.close > 1",
            "entry": "rank(s.close)",
            "exit": "s.close < 1 |position.bars_held > 5",
            "exit1": null, "selection": "s.close > 2",
            "entry_threshold": "$th", "max_positions": 5, "saved_at": "2026-10-21T00:00:00Z",
        });
        std::fs::write(folder.join("1.json"), legacy.to_string()).unwrap();
        std::fs::write(folder.join("1.hidden"), "").unwrap();
        let store = StrategyStore::new(dir.path());
        // Read as it is, a legacy version is refused (the upgrade is the way in).
        assert!(store.get("s1", 1).is_err());
        let report = store.upgrade(false).unwrap();
        assert_eq!(
            (report.strategies, report.converted, report.already),
            (1, 1, 0)
        );
        assert!(store.get("s1", 1).is_err(), "a check writes nothing");
        store.upgrade(true).unwrap();
        let saved = store.get("s1", 1).unwrap();
        assert!(saved.hidden, "the marker stays");
        assert_eq!(
            (saved.name(), saved.saved_at.as_str()),
            ("旧形", "2026-10-21T00:00:00Z")
        );
        let definition = saved.definition().unwrap();
        assert_eq!(
            definition.filter.as_deref(),
            Some("s.volume > 0 & s.close > 1")
        );
        // The term that reads the position is the held-only column, the other stays the Exit.
        assert_eq!(definition.exit, "s.close < 1");
        assert_eq!(
            definition.exit_held.as_deref(),
            Some("position.bars_held > 5")
        );
        assert_eq!(
            definition.entry_threshold,
            Threshold::Parameter("th".into())
        );
        assert_eq!(definition.selection.as_deref(), Some("s.close > 2"));
        // Again: nothing to convert.
        let again = store.upgrade(true).unwrap();
        assert_eq!((again.converted, again.already), (0, 1));
    }

    #[test]
    fn the_exits_that_read_the_position_are_written_again_and_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let head = "import primary jquants.equity.daily as s\nentry(score = linear_score(s.close, 0, 1), threshold = 0.4)\n";
        // v1: only terms that read the position (renamed: results do not change); v2: a term
        // of the market beside one that reads the position (results may change); v3: a
        // script that already lowers; v4: a variable that reads the position, one `|`
        // argument with both kinds, and a Signal.
        let scripts = [
            format!("{head}exit(position.bars_held >= 5, s.close < position.entry_price * 0.9)\n"),
            format!("{head}exit(s.close > 100, position.bars_held >= 5)\n"),
            SCRIPT.to_owned(),
            format!(
                "{head}stop = s.close < position.entry_price * 0.9\nexit(stop, s.volume < 10 | position.bars_held >= 5, signal = linear_score(s.close, 0, 1), threshold = 0.9)\n"
            ),
        ];
        for (k, text) in scripts.iter().enumerate() {
            write_version(
                dir.path(),
                "s1",
                k as u32 + 1,
                &[("script", serde_json::json!(text))],
            );
        }
        let store = StrategyStore::new(dir.path());
        // Read as they are, the versions that read the position in `exit(…)` are refused.
        assert!(store.get("s1", 1).unwrap().definition().is_err());
        let record = dir.path().join("strategies").join(EXIT_SPLIT_FILE);
        let checked = store.split_exits(false).unwrap();
        assert_eq!(
            (checked.converted, checked.already, checked.before_scripts),
            (3, 1, 0)
        );
        assert_eq!(
            checked.changes_results,
            vec![("s1".to_owned(), 2), ("s1".to_owned(), 4)]
        );
        assert!(
            store.get("s1", 1).unwrap().definition().is_err(),
            "a check writes nothing"
        );
        assert!(!record.exists());
        let report = store.split_exits(true).unwrap();
        assert_eq!(report, checked);
        let one = store.get("s1", 1).unwrap();
        assert!(
            one.script.contains(
                "exit_held(position.bars_held >= 5, s.close < position.entry_price * 0.9)"
            )
        );
        assert!(!one.script.contains("\nexit("));
        let two = store.get("s1", 2).unwrap().definition().unwrap();
        assert_eq!(two.exit, "s.close > 100");
        assert_eq!(two.exit_held.as_deref(), Some("position.bars_held >= 5"));
        let four = store.get("s1", 4).unwrap().definition().unwrap();
        assert_eq!(four.exit, "s.volume < 10");
        assert_eq!(
            four.exit_held.as_deref(),
            Some("s.close < position.entry_price * 0.9 | position.bars_held >= 5")
        );
        assert!(four.exit_signal.is_some());
        // The record keeps the script as it was, and what moved.
        let lines: Vec<serde_json::Value> = std::fs::read_to_string(&record)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["version"], 1);
        assert_eq!(lines[0]["changes_results"], false);
        assert_eq!(lines[0]["script_before"], scripts[0]);
        assert_eq!(lines[1]["changes_results"], true);
        assert_eq!(lines[1]["market"], serde_json::json!(["s.close > 100"]));
        assert_eq!(
            lines[1]["held"],
            serde_json::json!(["position.bars_held >= 5"])
        );
        // Again: nothing to write.
        let again = store.split_exits(true).unwrap();
        assert_eq!((again.converted, again.already), (0, 4));
        assert_eq!(std::fs::read_to_string(&record).unwrap().lines().count(), 3);
    }

    #[test]
    fn the_import_clauses_are_written_as_universe_and_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let body =
            "entry(score = linear_score(s.close, 0, 1), threshold = 0.4)\nexit(s.close < 1)\n";
        // v1: one clause; v2: every axis, indented; v3: no clause.
        let scripts = [
            format!("import primary jquants.equity.daily as s markets 113\n{body}"),
            format!(
                "import primary jquants.equity.daily as s price 500..1000 scales large70,core30 sectors 3700 markets 111,112\n{body}"
            ),
            SCRIPT.to_owned(),
        ];
        for (k, text) in scripts.iter().enumerate() {
            write_version(
                dir.path(),
                "s1",
                k as u32 + 1,
                &[("script", serde_json::json!(text))],
            );
        }
        let store = StrategyStore::new(dir.path());
        assert!(store.get("s1", 1).unwrap().definition().is_err());
        let record = dir.path().join("strategies").join(UNIVERSE_CLAUSES_FILE);
        let checked = store.move_clauses_to_universe(false).unwrap();
        assert_eq!(
            (checked.converted, checked.already, checked.before_scripts),
            (2, 1, 0)
        );
        assert!(!record.exists(), "a check writes nothing");
        assert_eq!(store.move_clauses_to_universe(true).unwrap(), checked);
        let one = store.get("s1", 1).unwrap();
        assert!(one.script.contains("universe(market_in(113))"));
        assert!(!one.script.contains("markets 113"));
        let two = store.get("s1", 2).unwrap().definition().unwrap();
        let restriction = two.restriction();
        assert_eq!(restriction.markets.codes(), vec![111, 112]);
        assert_eq!(restriction.sectors.codes(), vec!["3700"]);
        assert_eq!(restriction.scales.words(), vec!["core30", "large70"]);
        assert_eq!(
            (restriction.band.lo(), restriction.band.hi()),
            (Some(500.0), Some(1000.0))
        );
        let lines: Vec<serde_json::Value> = std::fs::read_to_string(&record)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["universe"], "universe(market_in(113))");
        assert_eq!(lines[0]["script_before"], scripts[0]);
        // Again: nothing to write.
        let again = store.move_clauses_to_universe(true).unwrap();
        assert_eq!((again.converted, again.already), (0, 3));
        assert_eq!(std::fs::read_to_string(&record).unwrap().lines().count(), 2);
    }

    fn write_version(dir: &Path, id: &str, version: u32, extra: &[(&str, serde_json::Value)]) {
        let mut row = serde_json::json!({
            "strategy_id": id, "version": version, "description": "名前", "script": SCRIPT,
            "saved_at": "2026-11-01T00:00:00Z",
        });
        for (key, value) in extra {
            row[key] = value.clone();
        }
        let folder = dir.join("strategies").join(id);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(format!("{version}.json")),
            serde_json::to_vec_pretty(&row).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn the_minimum_lots_are_recorded_then_taken_out_of_the_versions() {
        let dir = tempfile::tempdir().unwrap();
        write_version(
            dir.path(),
            "s1",
            1,
            &[("minimum_purchasable_lots", 5.into())],
        );
        write_version(
            dir.path(),
            "s1",
            2,
            &[("minimum_purchasable_lots", 1.into())],
        );
        write_version(dir.path(), "s2", 1, &[]);
        let store = StrategyStore::new(dir.path());
        let record = dir
            .path()
            .join("strategies")
            .join(REMOVED_MINIMUM_LOTS_FILE);

        // The check writes nothing.
        let checked = store.remove_minimum_lots(false).unwrap();
        assert_eq!(
            checked,
            KeyRemoval {
                strategies: 2,
                carrying: 2,
                recorded: 2,
                already: 1
            }
        );
        assert!(!record.exists());
        let before = std::fs::read_to_string(dir.path().join("strategies/s1/1.json")).unwrap();
        assert!(before.contains("minimum_purchasable_lots"));

        let done = store.remove_minimum_lots(true).unwrap();
        assert_eq!(done, checked);
        let rows: Vec<serde_json::Value> = std::fs::read_to_string(&record)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(
            rows,
            vec![
                serde_json::json!({"strategy_id": "s1", "version": 1, "minimum_purchasable_lots": 5}),
                serde_json::json!({"strategy_id": "s1", "version": 2, "minimum_purchasable_lots": 1}),
            ]
        );
        for (id, version) in [("s1", 1), ("s1", 2), ("s2", 1)] {
            let text =
                std::fs::read_to_string(dir.path().join(format!("strategies/{id}/{version}.json")))
                    .unwrap();
            assert!(!text.contains("minimum_purchasable_lots"), "{text}");
        }
        // Nothing else changed: the versions read as before.
        let second = store.get("s1", 2).unwrap();
        assert_eq!(second.script, SCRIPT);
        assert_eq!(second.saved_at, "2026-11-01T00:00:00Z");

        // Again: nothing to do, nothing added to the record.
        let again = store.remove_minimum_lots(true).unwrap();
        assert_eq!(
            again,
            KeyRemoval {
                strategies: 2,
                carrying: 0,
                recorded: 0,
                already: 3
            }
        );
        assert_eq!(std::fs::read_to_string(&record).unwrap().lines().count(), 2);
    }

    #[test]
    fn the_holding_limits_are_recorded_then_taken_out_of_the_versions() {
        let dir = tempfile::tempdir().unwrap();
        write_version(dir.path(), "s1", 1, &[("max_positions", 5.into())]);
        write_version(
            dir.path(),
            "s1",
            2,
            &[
                ("max_positions", 3.into()),
                ("max_position_ratio", 0.25.into()),
            ],
        );
        // A null is a key to take out with nothing to record.
        write_version(
            dir.path(),
            "s2",
            1,
            &[("max_positions", serde_json::Value::Null)],
        );
        write_version(dir.path(), "s3", 1, &[]);
        let store = StrategyStore::new(dir.path());
        let record = dir.path().join("strategies").join(REMOVED_SLOTS_FILE);

        let checked = store.remove_slots(false).unwrap();
        assert_eq!(
            checked,
            KeyRemoval {
                strategies: 3,
                carrying: 3,
                recorded: 2,
                already: 1
            }
        );
        assert!(!record.exists(), "a check writes nothing");

        assert_eq!(store.remove_slots(true).unwrap(), checked);
        let rows: Vec<serde_json::Value> = std::fs::read_to_string(&record)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(
            rows,
            vec![
                serde_json::json!({"strategy_id": "s1", "version": 1, "max_positions": 5}),
                serde_json::json!({"strategy_id": "s1", "version": 2, "max_positions": 3, "max_position_ratio": 0.25}),
            ]
        );
        for (id, version) in [("s1", 1), ("s1", 2), ("s2", 1), ("s3", 1)] {
            let text =
                std::fs::read_to_string(dir.path().join(format!("strategies/{id}/{version}.json")))
                    .unwrap();
            assert!(!text.contains("max_position"), "{text}");
        }
        // The versions read as before otherwise.
        let second = store.get("s1", 2).unwrap();
        assert_eq!(second.script, SCRIPT);
        assert_eq!(second.saved_at, "2026-11-01T00:00:00Z");
        // Again: nothing to do, nothing added to the record.
        let again = store.remove_slots(true).unwrap();
        assert_eq!((again.carrying, again.recorded, again.already), (0, 0, 4));
        assert_eq!(std::fs::read_to_string(&record).unwrap().lines().count(), 2);
    }

    #[test]
    fn a_version_still_carrying_the_slots_reads_before_they_are_taken_out() {
        let dir = tempfile::tempdir().unwrap();
        write_version(dir.path(), "s1", 1, &[("max_positions", 5.into())]);
        let store = StrategyStore::new(dir.path());
        let saved = store.get("s1", 1).unwrap();
        assert_eq!(saved.script, SCRIPT);
        assert!(saved.definition().is_ok());
    }

    #[test]
    fn a_version_with_a_key_this_build_does_not_know_is_reported_and_nothing_is_written() {
        let dir = tempfile::tempdir().unwrap();
        write_version(
            dir.path(),
            "s1",
            1,
            &[("minimum_purchasable_lots", 5.into())],
        );
        write_version(
            dir.path(),
            "s1",
            2,
            &[("minimum_purchasable_lots", 2.into()), ("note", "x".into())],
        );
        let store = StrategyStore::new(dir.path());
        let error = store.remove_minimum_lots(true).unwrap_err();
        assert!(error.contains("s1/2") && error.contains("note"), "{error}");
        let first = std::fs::read_to_string(dir.path().join("strategies/s1/1.json")).unwrap();
        assert!(first.contains("minimum_purchasable_lots"));
        assert!(
            !dir.path()
                .join("strategies")
                .join(REMOVED_MINIMUM_LOTS_FILE)
                .exists()
        );
    }

    #[test]
    fn a_version_saved_before_scripts_has_its_lots_recorded_and_its_file_left_to_the_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("strategies/s1");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("1.json"),
            serde_json::json!({
                "strategy_id": "s1", "version": 1, "description": "x", "declarations": "",
                "entry": "", "exit": "", "entry_threshold": 1.0, "minimum_purchasable_lots": 4,
                "saved_at": "2026-10-01T00:00:00Z",
            })
            .to_string(),
        )
        .unwrap();
        let store = StrategyStore::new(dir.path());
        let done = store.remove_minimum_lots(true).unwrap();
        assert_eq!((done.carrying, done.recorded), (1, 1));
        let text = std::fs::read_to_string(folder.join("1.json")).unwrap();
        assert!(
            text.contains("minimum_purchasable_lots"),
            "left for upgrade: {text}"
        );
        let record = std::fs::read_to_string(
            dir.path()
                .join("strategies")
                .join(REMOVED_MINIMUM_LOTS_FILE),
        )
        .unwrap();
        assert!(
            record.contains("\"minimum_purchasable_lots\":4"),
            "{record}"
        );
    }
}
