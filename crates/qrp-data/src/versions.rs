//! Append-only, versioned definition files in the data root (Feature and Strategy
//! definitions; docs/spec/feature.md §6, strategy.md §6).
//!
//! `<dir>/<id>/<version>.json` holds one saved version and is never rewritten;
//! `<dir>/<id>/<version>.hidden` (empty) marks it hidden, and `<dir>/<id>/deleted` (empty)
//! marks the whole id deleted (nothing is removed from the disk). Ids are `<prefix><n>` (`n >= 1`,
//! no leading zero). A version file is written under a temporary name and hard-linked into
//! place, which fails when the version already exists, so two saves never take the same
//! version. A new id takes the next free `<prefix><n>` directory the same way.

use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde::de::DeserializeOwned;

/// The marker file of a deleted id.
const DELETED: &str = "deleted";

/// Distinguishes the temporary files of saves running at once in this process.
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum StoreError {
    /// No such id or version.
    NotFound,
    /// An overwrite named a version that is not the latest: another save came after it. Holds
    /// the latest version.
    Changed(u32),
    Io(String, io::Error),
    Corrupt(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::NotFound => write!(f, "no such saved version"),
            StoreError::Changed(latest) => write!(f, "version {latest} was saved after it"),
            StoreError::Io(what, error) => write!(f, "{what}: {error}"),
            StoreError::Corrupt(what) => write!(f, "{what} is malformed"),
        }
    }
}

impl std::error::Error for StoreError {}

pub type StoreResult<T> = std::result::Result<T, StoreError>;

fn io_error(what: impl Into<String>) -> impl FnOnce(io::Error) -> StoreError {
    let what = what.into();
    move |error| StoreError::Io(what, error)
}

pub struct VersionStore {
    dir: PathBuf,
    prefix: char,
}

impl VersionStore {
    pub fn new(dir: PathBuf, prefix: char) -> VersionStore {
        VersionStore { dir, prefix }
    }

    /// `n` of a `<prefix><n>` id.
    fn number(&self, id: &str) -> Option<u64> {
        let digits = id.strip_prefix(self.prefix)?;
        if digits.is_empty()
            || digits.starts_with('0')
            || !digits.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        digits.parse().ok()
    }

    /// Every id, by number.
    pub fn ids(&self) -> StoreResult<Vec<String>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(io_error(format!("read {}", self.dir.display()))(error)),
        };
        let mut ids: Vec<(u64, String)> = Vec::new();
        for entry in entries {
            let entry = entry.map_err(io_error(format!("read {}", self.dir.display())))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(n) = self.number(&name) {
                ids.push((n, name));
            }
        }
        ids.sort();
        Ok(ids.into_iter().map(|(_, id)| id).collect())
    }

    /// The saved version numbers of `id`, ascending (`NotFound` for an invalid id).
    pub fn versions(&self, id: &str) -> StoreResult<Vec<u32>> {
        if self.number(id).is_none() {
            return Err(StoreError::NotFound);
        }
        let dir = self.dir.join(id);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::NotFound);
            }
            Err(error) => return Err(io_error(format!("read {}", dir.display()))(error)),
        };
        let mut numbers: Vec<u32> = entries
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.strip_suffix(".json")
                    .and_then(|n| n.parse::<u32>().ok())
                    .filter(|n| *n > 0)
            })
            .collect();
        numbers.sort();
        Ok(numbers)
    }

    /// One version, or `NotFound`.
    pub fn read<T: DeserializeOwned>(&self, id: &str, version: u32) -> StoreResult<T> {
        if self.number(id).is_none() {
            return Err(StoreError::NotFound);
        }
        let path = self.dir.join(id).join(format!("{version}.json"));
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::NotFound);
            }
            Err(error) => return Err(io_error(format!("read {}", path.display()))(error)),
        };
        serde_json::from_slice(&bytes).map_err(|_| StoreError::Corrupt(path.display().to_string()))
    }

    pub fn is_hidden(&self, id: &str, version: u32) -> bool {
        self.number(id).is_some() && self.dir.join(id).join(format!("{version}.hidden")).exists()
    }

    /// Marks an existing version hidden (not a deletion). Hiding twice is a no-op.
    pub fn hide(&self, id: &str, version: u32) -> StoreResult<()> {
        if self.number(id).is_none() || !self.dir.join(id).join(format!("{version}.json")).is_file()
        {
            return Err(StoreError::NotFound);
        }
        let marker = self.dir.join(id).join(format!("{version}.hidden"));
        fs::write(&marker, b"").map_err(io_error(format!("write {}", marker.display())))
    }

    /// Whether `id` was deleted (not removed: its versions stay on disk and can be read by
    /// id and version; the callers leave it out of their lists).
    pub fn is_deleted(&self, id: &str) -> bool {
        self.number(id).is_some() && self.dir.join(id).join(DELETED).exists()
    }

    /// Marks an existing id deleted (`<dir>/<id>/deleted`, empty; not a physical deletion).
    /// Deleting twice is a no-op. The id is never taken again.
    pub fn mark_deleted(&self, id: &str) -> StoreResult<()> {
        if self.number(id).is_none() || !self.dir.join(id).is_dir() {
            return Err(StoreError::NotFound);
        }
        let marker = self.dir.join(id).join(DELETED);
        fs::write(&marker, b"").map_err(io_error(format!("write {}", marker.display())))
    }

    /// Appends a version: under a new id when `id` is `None`, else the next version of that
    /// id (`NotFound` when it does not exist). `make(id, version)` builds the record.
    pub fn append<T: Serialize>(
        &self,
        id: Option<&str>,
        make: impl Fn(&str, u32) -> T,
    ) -> StoreResult<T> {
        fs::create_dir_all(&self.dir)
            .map_err(io_error(format!("create {}", self.dir.display())))?;
        let id = match id {
            Some(id) => {
                if self.number(id).is_none() || !self.dir.join(id).is_dir() {
                    return Err(StoreError::NotFound);
                }
                id.to_owned()
            }
            None => self.create_id()?,
        };
        let dir = self.dir.join(&id);
        loop {
            let next = self.versions(&id)?.into_iter().max().unwrap_or(0) + 1;
            let record = make(&id, next);
            let bytes = serde_json::to_vec_pretty(&record)
                .map_err(|e| StoreError::Corrupt(format!("encode version: {e}")))?;
            let unique = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let tmp = dir.join(format!(".{next}.{}.{unique}.tmp", std::process::id()));
            // Synced before the link, so a power loss never leaves a linked but empty version.
            fs::File::create(&tmp)
                .and_then(|mut file| {
                    file.write_all(&bytes)?;
                    file.sync_all()
                })
                .map_err(io_error(format!("write {}", tmp.display())))?;
            let path = dir.join(format!("{next}.json"));
            let linked = fs::hard_link(&tmp, &path);
            let _ = fs::remove_file(&tmp);
            match linked {
                Ok(()) => {
                    crate::store::sync_dir(&dir)
                        .map_err(io_error(format!("sync {}", dir.display())))?;
                    return Ok(record);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(io_error(format!("link {}", path.display()))(error)),
            }
        }
    }

    /// Replaces the record of an existing version in place (a format upgrade of the stored
    /// records; a save never rewrites a version). The `.hidden` marker stays.
    pub fn rewrite<T: Serialize>(&self, id: &str, version: u32, record: &T) -> StoreResult<()> {
        let path = self.dir.join(id).join(format!("{version}.json"));
        if self.number(id).is_none() || !path.is_file() {
            return Err(StoreError::NotFound);
        }
        let bytes = serde_json::to_vec_pretty(record)
            .map_err(|e| StoreError::Corrupt(format!("encode version: {e}")))?;
        let unique = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .dir
            .join(id)
            .join(format!(".{version}.{}.{unique}.tmp", std::process::id()));
        fs::File::create(&tmp)
            .and_then(|mut file| {
                file.write_all(&bytes)?;
                file.sync_all()
            })
            .map_err(io_error(format!("write {}", tmp.display())))?;
        fs::rename(&tmp, &path).map_err(io_error(format!("replace {}", path.display())))?;
        crate::store::sync_dir(&self.dir.join(id))
            .map_err(io_error(format!("sync {}", self.dir.join(id).display())))
    }

    fn create_id(&self) -> StoreResult<String> {
        let mut next = fs::read_dir(&self.dir)
            .map_err(io_error(format!("read {}", self.dir.display())))?
            .filter_map(|e| e.ok())
            .filter_map(|e| self.number(&e.file_name().to_string_lossy()))
            .max()
            .unwrap_or(0)
            + 1;
        loop {
            let id = format!("{}{next}", self.prefix);
            match fs::create_dir(self.dir.join(&id)) {
                Ok(()) => return Ok(id),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => next += 1,
                Err(error) => return Err(io_error(format!("create {id}"))(error)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A format upgrade replaces the file of a version that already exists (`rename` over it
    /// must work on Windows too: the Windows check runs this), keeps the hidden marker, and
    /// leaves no temporary file.
    #[test]
    fn versions_rewrite_replaces_the_existing_file_and_keeps_the_marker() {
        let root = tempfile::tempdir().unwrap();
        let store = VersionStore::new(root.path().to_path_buf(), 's');
        let saved = store
            .append(
                None,
                |id, version| serde_json::json!({"id": id, "version": version, "text": "old"}),
            )
            .unwrap();
        let id = saved["id"].as_str().unwrap().to_owned();
        store.hide(&id, 1).unwrap();
        let replaced = serde_json::json!({"id": id, "version": 1, "text": "new"});
        store.rewrite(&id, 1, &replaced).unwrap();
        // Twice: the second replaces what the first wrote.
        store.rewrite(&id, 1, &replaced).unwrap();
        let read: serde_json::Value = store.read(&id, 1).unwrap();
        assert_eq!(read["text"], "new");
        let names: Vec<String> = fs::read_dir(root.path().join(&id))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
        assert!(names.contains(&"1.hidden".to_owned()), "{names:?}");
        assert!(matches!(
            store.rewrite(&id, 2, &replaced),
            Err(StoreError::NotFound)
        ));
    }
}
