//! The saved Features as the DSL's Feature calls find them (docs/spec/dsl.md §9).

use std::fmt::Write as _;
use std::path::Path;

use qrp_dsl::expand::{FeatureLookup, FeatureSource, Lookup};
use sha2::{Digest, Sha256};

use crate::parts::{self, PartStore};
use crate::store::{FeatureStore, StoreError};

/// A snapshot of every saved version, read once: the lookup of one request.
pub struct Library {
    versions: Vec<Entry>,
}

struct Entry {
    source: FeatureSource,
    hidden: bool,
}

impl Library {
    /// Reads every saved version of the Features in `data_root`.
    pub fn load(data_root: &Path) -> Result<Library, StoreError> {
        Library::load_with_parts(data_root)
    }

    /// Every saved Feature and every export of a saved part (the part's expressions are
    /// Features with one signature, `part__export`, that may also read `position`).
    pub fn load_with_parts(data_root: &Path) -> Result<Library, StoreError> {
        let mut library = Library::of(&FeatureStore::new(data_root))?;
        library.add_parts(&PartStore::new(data_root))?;
        Ok(library)
    }

    /// Adds the exports of every saved part version; a version whose source no longer reads
    /// has no exports (a call of it is not found).
    pub fn add_parts(&mut self, store: &PartStore) -> Result<(), StoreError> {
        for part in store.list()? {
            for v in part.versions {
                let Ok(compiled) = parts::compile(&v.source) else {
                    continue;
                };
                for export in &compiled.exports {
                    self.versions.push(Entry {
                        hidden: v.hidden,
                        source: FeatureSource {
                            feature_id: format!("{}.{}", v.part_id, export.name),
                            version: v.version,
                            name: parts::call_name(&v.name, &export.name),
                            source: compiled.feature_source(export),
                            snapshots: compiled.snapshot_sources(export),
                        },
                    });
                }
            }
        }
        Ok(())
    }

    pub fn of(store: &FeatureStore) -> Result<Library, StoreError> {
        let mut versions = Vec::new();
        for feature in store.list()? {
            for v in feature.versions {
                versions.push(Entry {
                    hidden: v.hidden,
                    source: FeatureSource {
                        feature_id: v.feature_id,
                        version: v.version,
                        name: v.name,
                        source: v.source,
                        snapshots: Vec::new(),
                    },
                });
            }
        }
        Ok(Library { versions })
    }

    /// A digest of everything a call can resolve to: every saved version with its name, its
    /// source and whether it is hidden. A result computed over one library is the result of
    /// another only when the two have the same fingerprint.
    pub fn fingerprint(&self) -> String {
        let mut entries: Vec<&Entry> = self.versions.iter().collect();
        entries.sort_by(|a, b| {
            (&a.source.feature_id, a.source.version).cmp(&(&b.source.feature_id, b.source.version))
        });
        let mut hasher = Sha256::new();
        for e in entries {
            let version = e.source.version.to_string();
            let hidden = [u8::from(e.hidden)];
            for part in [
                e.source.feature_id.as_bytes(),
                version.as_bytes(),
                e.source.name.as_bytes(),
                &hidden,
                e.source.source.as_bytes(),
            ] {
                // Length first, so that parts cannot run into each other.
                hasher.update((part.len() as u64).to_le_bytes());
                hasher.update(part);
            }
            // Only an export that brings snapshots has these, so that the fingerprint of every
            // other library stays what it was.
            for snapshot in &e.source.snapshots {
                for part in [snapshot.name.as_bytes(), snapshot.source.as_bytes()] {
                    hasher.update((part.len() as u64).to_le_bytes());
                    hasher.update(part);
                }
            }
        }
        hasher.finalize().iter().fold(String::new(), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
    }

    /// No Feature at all.
    pub fn empty() -> Library {
        Library {
            versions: Vec::new(),
        }
    }

    /// The `feature_id` of another Feature that has a version named `name`, if any: a name
    /// may belong to one Feature only (a second Feature with it could not be called).
    pub fn name_taken_by(&self, name: &str, feature_id: Option<&str>) -> Option<&str> {
        self.versions
            .iter()
            .find(|e| e.source.name == name && Some(e.source.feature_id.as_str()) != feature_id)
            .map(|e| e.source.feature_id.as_str())
    }
}

impl FeatureLookup for Library {
    fn find(&self, name: &str, version: Option<u32>) -> Lookup {
        let mut found: Option<&Entry> = None;
        for entry in self.versions.iter().filter(|e| e.source.name == name) {
            match version {
                Some(v) if entry.source.version != v => continue,
                None if entry.hidden => continue,
                _ => {}
            }
            match found {
                Some(best) if best.source.feature_id != entry.source.feature_id => {
                    return Lookup::Ambiguous;
                }
                Some(best) if best.source.version >= entry.source.version => {}
                _ => found = Some(entry),
            }
        }
        match found {
            Some(entry) => Lookup::Found(entry.source.clone()),
            None => Lookup::NotFound,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewVersion;

    fn save(store: &FeatureStore, id: Option<&str>, name: &str, source: &str) {
        store
            .save(
                id,
                &NewVersion {
                    name,
                    description: "d",
                    purpose: "",
                    source,
                    digest: "x",
                    saved_at: "2026-11-03T00:00:00Z",
                },
            )
            .unwrap();
    }

    #[test]
    fn the_fingerprint_follows_what_a_call_can_resolve_to() {
        let dir = tempfile::tempdir().unwrap();
        let store = FeatureStore::new(dir.path());
        save(&store, None, "rsi", "one");
        let fingerprint = || Library::of(&store).unwrap().fingerprint();
        let one = fingerprint();
        assert_eq!(one, fingerprint(), "the same library");
        save(&store, Some("f1"), "rsi", "two");
        let two = fingerprint();
        assert_ne!(one, two, "a new version");
        store.hide("f1", 2).unwrap();
        assert_ne!(
            two,
            fingerprint(),
            "a hidden version is not what a call reads"
        );
        assert_ne!(Library::empty().fingerprint(), one);
    }

    #[test]
    fn the_latest_visible_version_and_a_named_version_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let store = FeatureStore::new(dir.path());
        save(&store, None, "rsi", "one");
        save(&store, Some("f1"), "rsi", "two");
        save(&store, Some("f1"), "rsi", "three");
        store.hide("f1", 3).unwrap();
        save(&store, None, "other", "x");
        let library = Library::of(&store).unwrap();
        let version = |v| match library.find("rsi", v) {
            Lookup::Found(f) => f.version,
            _ => 0,
        };
        assert_eq!(version(None), 2, "the hidden version 3 is passed over");
        assert_eq!(version(Some(1)), 1);
        assert_eq!(version(Some(3)), 3, "a hidden version can be named");
        assert_eq!(version(Some(4)), 0);
        assert!(matches!(library.find("nope", None), Lookup::NotFound));
        assert_eq!(library.name_taken_by("rsi", Some("f2")), Some("f1"));
        assert_eq!(library.name_taken_by("rsi", Some("f1")), None);
    }

    #[test]
    fn two_features_with_one_name_are_ambiguous() {
        let dir = tempfile::tempdir().unwrap();
        let store = FeatureStore::new(dir.path());
        save(&store, None, "same", "a");
        save(&store, None, "same", "b");
        let library = Library::of(&store).unwrap();
        assert!(matches!(library.find("same", None), Lookup::Ambiguous));
    }
}
