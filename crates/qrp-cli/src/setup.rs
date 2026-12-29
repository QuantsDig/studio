//! What the data settings screen saves in the data root (docs/spec/data.md §1):
//!
//! - `credentials/jquants`: the J-Quants API key, one line, mode 0600 in a 0700 directory.
//!   Never read back to the screen. (The 日本銀行 API needs no key.)
//! - `credentials/jquants-rate-limit`: the J-Quants requests per minute.
//! - `settings.json`: `target_gross_budget_jpy` and `minimum_purchasable_lots`.
//! - `daily.json`: whether the daily fetch is enabled, the first day it covers, and its last
//!   run.
//!
//! Each file is written to a temporary file of its own, synced and renamed into place
//! ([`replace_file`]).

use std::io;
use std::path::Path;
use std::sync::Mutex;

use qrp_data::Date;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::error::{Context, Error, Result};
use crate::fetch;
use crate::home::replace_file;

/// The longest API key accepted.
const MAX_KEY_LEN: usize = 4096;

/// Whether `key` is acceptable as the J-Quants API key: a token of visible ASCII.
pub fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= MAX_KEY_LEN && key.bytes().all(|b| b.is_ascii_graphic())
}

/// Writes the J-Quants API key, private to the owner.
pub fn write_credential(data_root: &Path, key: &str) -> Result<()> {
    write_key(&fetch::credential_path(data_root), key)
}

/// Writes the API key to `path`, readable by its owner only (Unix mode 0600 in a 0700
/// directory; on Windows a DACL that allows the current user alone).
///
/// The key is a secret: where the process has a key store it is kept wrapped
/// ([`crate::secret_file`]).
pub fn write_key(path: &Path, key: &str) -> Result<()> {
    let dir = path.parent().expect("a credentials file has a directory");
    crate::private::create_dir_private(dir).context(|| format!("create {}", dir.display()))?;
    crate::secret_file::write(path, format!("{key}\n").as_bytes())
}

/// Writes the J-Quants requests per minute.
pub fn write_rate_limit(data_root: &Path, per_minute: u32) -> Result<()> {
    write_private(
        &fetch::rate_limit_path(data_root),
        &format!("{per_minute}\n"),
    )
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    let dir = path.parent().expect("a credentials file has a directory");
    crate::private::create_dir_private(dir).context(|| format!("create {}", dir.display()))?;
    replace_file(path, text.as_bytes(), 0o600)
}

/// The Settings of population checks (docs/spec/population.md).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Settings {
    pub target_gross_budget_jpy: u64,
    pub minimum_purchasable_lots: u64,
    /// Whether the trial calculations withhold the tax as a withholding account does
    /// (docs/spec/costs.md). On when saved without it.
    #[serde(default = "withholding_default")]
    pub withholding_tax: bool,
    /// Whether the runs' budget (the candidates' price limit) follows the Strategy's own
    /// cash instead of the fixed `target_gross_budget_jpy` (docs/spec/population.md rule 8).
    /// Off when saved without it: the results of an older save do not change.
    #[serde(default)]
    pub budget_follows_cash: bool,
}

fn withholding_default() -> bool {
    true
}

/// The saved Settings, or `None` before the first save.
pub fn settings(data_root: &Path) -> Result<Option<Settings>> {
    read_json(&data_root.join("settings.json"))
}

pub fn write_settings(data_root: &Path, settings: Settings) -> Result<()> {
    write_json(&data_root.join("settings.json"), &settings)
}

/// The daily fetch of J-Quants (docs/spec/data.md §1).
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Daily {
    pub enabled: bool,
    /// The first day of the plan that enabled it: where the daily fetch starts while nothing
    /// is fetched yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Date>,
    /// The JST hour (0..=23) from which the day's run is due; absent is
    /// [`crate::daily::HOUR_JST`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hour_jst: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run: Option<DailyRun>,
    /// The JST hour (0..=23) from which the compute of the day before is due; absent is
    /// [`crate::compute::HOUR_JST`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_hour_jst: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute: Option<ComputeRun>,
}

/// One run of the daily batch's compute (docs/spec/data.md §1.1): the Data Plane's last day it
/// brought the derived store, the Paper Tradings and the report to.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ComputeRun {
    pub day: Date,
    pub at: String,
    /// `DONE`, or `DERIVED_FAILED`.
    pub outcome: String,
    /// The runs of this day's compute, this one included.
    pub attempts: u32,
    /// When a failed compute is run again (seconds since the epoch); absent once given up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<i64>,
}

/// One run of the daily fetch: the JST day it ran for and what it did.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct DailyRun {
    pub day: Date,
    pub at: String,
    /// `QUEUED` (with `task`), `UP_TO_DATE`, `NOT_PUBLISHED`, or the connection check's error
    /// code.
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<u64>,
    /// When a `NOT_PUBLISHED` run, or one with a part that failed in a way a later try can end,
    /// is checked again (seconds since the epoch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<i64>,
    /// How many runs of the same slot (JST day) came before this one: the ladder of the waits
    /// between the tries of a failed part ([`crate::daily::RETRY_BACKOFF`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub retries: u32,
    /// The 日本銀行 USD/JPY part of the run; absent in a run before it (2026-10-25).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boj: Option<BojRun>,
    /// The JPX delisting part of the run; absent in a run before it (2026-10-30).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jpx: Option<crate::delisting::JpxRun>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The 日本銀行 USD/JPY part of a daily run.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct BojRun {
    /// `QUEUED` (with `task`), `UP_TO_DATE`, `BOJ_TASK_ACTIVE`, `BOJ_DAILY_FAILED`, or the
    /// check's error code.
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<u64>,
}

pub fn daily(data_root: &Path) -> Result<Daily> {
    Ok(read_json(&data_root.join("daily.json"))?.unwrap_or_default())
}

/// Held for each read-modify-write of `daily.json` (the screen and the daily scheduler both
/// change it).
static DAILY: Mutex<()> = Mutex::new(());

/// Changes `daily.json` as `change` says, reading it again under a lock so that a change
/// made since the caller last read it (the screen disabling the daily fetch while the
/// scheduler checked the subscription) is kept. Returns what was written.
pub fn update_daily(data_root: &Path, change: impl FnOnce(&mut Daily)) -> Result<Daily> {
    let _one = DAILY.lock().unwrap_or_else(|e| e.into_inner());
    let mut daily = daily(data_root)?;
    change(&mut daily);
    write_json(&data_root.join("daily.json"), &daily)?;
    Ok(daily)
}

#[cfg(test)]
pub fn write_daily(data_root: &Path, daily: &Daily) -> Result<()> {
    update_daily(data_root, |d| *d = daily.clone()).map(drop)
}

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match qrp_data::fsys::read_replaced(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| Error::Op(format!("{} is malformed: {error}", path.display()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::Io(format!("read {}", path.display()), error)),
    }
}

pub(crate) fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| Error::Op(format!("encode {}: {error}", path.display())))?;
    replace_file(path, &bytes, 0o666)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[cfg(unix)]
    #[test]
    fn keys_are_written_private_and_read_back_by_the_fetch() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "abc-DEF_123").unwrap();
        let path = fetch::credential_path(root);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let dir_mode = fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(dir_mode & 0o777, 0o700);
        assert_eq!(fetch::credential(root).unwrap(), "abc-DEF_123");
        write_rate_limit(root, 60).unwrap();
        assert_eq!(fetch::jquants_per_minute(root).unwrap(), 60);
    }

    #[test]
    fn a_key_is_read_back_by_the_fetch_only_while_private() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "abc-DEF_123").unwrap();
        assert_eq!(fetch::credential(root).unwrap(), "abc-DEF_123");
        // A key file written another way (not private) is refused.
        let path = fetch::credential_path(root);
        fs::remove_file(&path).unwrap();
        crate::private::write_plain(&path, b"abc-DEF_123\n");
        assert_eq!(
            fetch::credential(root).unwrap_err(),
            "JQUANTS_CREDENTIAL_NOT_PRIVATE"
        );
    }

    #[test]
    fn key_shapes() {
        assert!(valid_key("token.with-symbols_1"));
        assert!(!valid_key(""));
        assert!(!valid_key("has space"));
        assert!(!valid_key("line\nbreak"));
    }
}
