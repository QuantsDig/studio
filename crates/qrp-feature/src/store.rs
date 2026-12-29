//! Saved Feature definitions in the data root (docs/spec/feature.md §2.1, §6):
//! `features/f<n>/<version>.json`, append-only, through [`qrp_data::versions`].

use std::path::Path;

pub use qrp_data::versions::StoreError;
use qrp_data::versions::VersionStore;
use serde::{Deserialize, Serialize};

/// One saved version.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Version {
    pub feature_id: String,
    pub version: u32,
    pub name: String,
    pub description: String,
    pub purpose: String,
    /// Parameter declarations, `input` declarations and the expression, as entered.
    pub source: String,
    /// SHA-256 of the canonical form (docs/spec/dsl.md §7).
    pub digest: String,
    /// When it was saved (UTC, RFC 3339).
    pub saved_at: String,
    #[serde(skip_deserializing)]
    pub hidden: bool,
}

/// A Feature: its versions, oldest first.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Feature {
    pub feature_id: String,
    pub versions: Vec<Version>,
}

/// What a save writes besides the identity the store assigns.
pub struct NewVersion<'a> {
    pub name: &'a str,
    pub description: &'a str,
    pub purpose: &'a str,
    pub source: &'a str,
    pub digest: &'a str,
    pub saved_at: &'a str,
}

type Result<T> = std::result::Result<T, StoreError>;

pub struct FeatureStore {
    store: VersionStore,
}

impl FeatureStore {
    pub fn new(data_root: &Path) -> FeatureStore {
        FeatureStore {
            store: VersionStore::new(data_root.join("features"), 'f'),
        }
    }

    /// Every Feature, by `feature_id` number, with every version (hidden ones included).
    pub fn list(&self) -> Result<Vec<Feature>> {
        let mut features = Vec::new();
        for feature_id in self.store.ids()? {
            let versions = self
                .store
                .versions(&feature_id)?
                .into_iter()
                .map(|n| self.get(&feature_id, n))
                .collect::<Result<Vec<_>>>()?;
            if !versions.is_empty() {
                features.push(Feature {
                    feature_id,
                    versions,
                });
            }
        }
        Ok(features)
    }

    /// One version, or `NotFound`.
    pub fn get(&self, feature_id: &str, version: u32) -> Result<Version> {
        let mut saved: Version = self.store.read(feature_id, version)?;
        if saved.feature_id != feature_id || saved.version != version {
            return Err(StoreError::Corrupt(format!("{feature_id}/{version}.json")));
        }
        saved.hidden = self.store.is_hidden(feature_id, version);
        Ok(saved)
    }

    /// Appends a version: a new Feature when `feature_id` is `None`, else the next version of
    /// that Feature (`NotFound` when it does not exist).
    pub fn save(&self, feature_id: Option<&str>, new: &NewVersion<'_>) -> Result<Version> {
        self.store.append(feature_id, |id, version| Version {
            feature_id: id.to_owned(),
            version,
            name: new.name.to_owned(),
            description: new.description.to_owned(),
            purpose: new.purpose.to_owned(),
            source: new.source.to_owned(),
            digest: new.digest.to_owned(),
            saved_at: new.saved_at.to_owned(),
            hidden: false,
        })
    }

    /// Marks one version hidden (not a deletion). Hiding a hidden version is a no-op.
    pub fn hide(&self, feature_id: &str, version: u32) -> Result<Version> {
        self.store.hide(feature_id, version)?;
        self.get(feature_id, version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new<'a>(name: &'a str, source: &'a str) -> NewVersion<'a> {
        NewVersion {
            name,
            description: "d",
            purpose: "",
            source,
            digest: "x",
            saved_at: "2026-10-20T00:00:00Z",
        }
    }

    #[test]
    fn saves_append_versions_and_hide_keeps_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = FeatureStore::new(dir.path());
        assert!(store.list().unwrap().is_empty());
        let first = store.save(None, &new("a", "s1")).unwrap();
        assert_eq!((first.feature_id.as_str(), first.version), ("f1", 1));
        let second = store.save(Some("f1"), &new("a2", "s2")).unwrap();
        assert_eq!(second.version, 2);
        let other = store.save(None, &new("b", "s3")).unwrap();
        assert_eq!(other.feature_id, "f2");
        assert!(matches!(
            store.save(Some("f9"), &new("x", "y")),
            Err(StoreError::NotFound)
        ));
        assert!(matches!(
            store.save(Some("../x"), &new("x", "y")),
            Err(StoreError::NotFound)
        ));

        let hidden = store.hide("f1", 1).unwrap();
        assert!(hidden.hidden);
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].versions.len(), 2);
        assert!(listed[0].versions[0].hidden);
        assert!(!listed[0].versions[1].hidden);
        // The saved version is still there, unchanged.
        let again = store.get("f1", 1).unwrap();
        assert_eq!((again.name.as_str(), again.source.as_str()), ("a", "s1"));
        assert!(matches!(store.get("f1", 3), Err(StoreError::NotFound)));
        assert!(matches!(store.hide("f1", 3), Err(StoreError::NotFound)));
    }

    #[test]
    fn concurrent_saves_take_distinct_versions() {
        let dir = tempfile::tempdir().unwrap();
        let store = FeatureStore::new(dir.path());
        store.save(None, &new("a", "s")).unwrap();
        let versions: Vec<u32> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| store.save(Some("f1"), &new("a", "s")).unwrap().version))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let mut sorted = versions.clone();
        sorted.sort();
        assert_eq!(sorted, (2..=9).collect::<Vec<u32>>());
    }
}
