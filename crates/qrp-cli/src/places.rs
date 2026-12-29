//! The places under the data root that hold a Data Plane of their own (旧番号 1654).
//!
//! The data root's own Data Plane is moved to a new format by `upgrade-data-plane` (fetch.rs).
//! Two places under it are Data Planes too, and a build that changed the format left each
//! unreadable (`DATA_PLANE_FORMAT_OUTDATED`) until someone remembered it (six times counted
//! at the entrances, 旧番号 1641): the install's synthetic demo (`demo/`, demo.rs) and the made-up
//! pair's place (`synth-fx/`, fx_synthetic.rs). This list is the one place that says which
//! they are, and the entrances that bring a place up (the Service's start and
//! `upgrade-data-plane`) go through [`bring_all_up`], so a place added to the list is brought
//! up at both. `update` (the Service stopped) replaces the demo from the new dist
//! (`demo::refresh`) and leaves the made-up pair's place to the Service's start. A third place that opens a Data Plane under the
//! data root without being listed fails `every_place_that_opens_a_data_plane_is_listed`.
//!
//! The public demo's `demo/` (public_demo.rs) is not listed: its home is made again at every
//! start, so it is never of an earlier format.

use std::path::Path;

/// A place with a Data Plane of its own.
pub struct Place {
    /// Its directory under the data root.
    pub name: &'static str,
    /// At the Service's start and for `upgrade-data-plane`: brings the place to the format this
    /// build reads. Returns what was done, `None` when there was nothing to do.
    pub bring_up: fn(&Path) -> Option<&'static str>,
}

/// Every place. In the order they are brought up.
pub const PLACES: &[Place] = &[
    Place {
        name: "demo",
        bring_up: crate::demo::bring_up_to_format,
    },
    Place {
        name: qrp_data::FX_SYNTHETIC_PLACE,
        bring_up: crate::fx_synthetic::bring_up_to_format,
    },
];

/// Brings every place to the format this build reads; what was done to each, by its name.
/// A place whose own start does it again later (the made-up pair's, before its hub connects)
/// finds nothing to do then.
pub fn bring_all_up(data_root: &Path) -> Vec<(&'static str, &'static str)> {
    PLACES
        .iter()
        .filter_map(|place| (place.bring_up)(data_root).map(|done| (place.name, done)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use qrp_data::DataPlane;

    fn readable(place: &Path) -> bool {
        DataPlane::new(place).open_view().is_ok()
    }

    /// One call brings every listed place of an earlier format up and nothing is left for a
    /// second; the data root's own Data Plane is not among them.
    #[test]
    fn one_call_brings_every_listed_place_up() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("data");
        std::fs::create_dir_all(root.join("data-plane/files")).unwrap();
        std::fs::write(root.join("data-plane/CURRENT"), "7").unwrap();
        assert!(bring_all_up(&root).is_empty(), "no place, nothing to do");
        crate::demo::tests::demo_of_format(&root, 11);
        crate::fx_synthetic::tests::outdated_place(&root);
        for place in PLACES {
            assert!(
                !readable(&root.join(place.name)),
                "{} is of an earlier format",
                place.name
            );
        }
        assert_eq!(
            bring_all_up(&root),
            vec![("demo", "upgraded"), ("synth-fx", "upgraded")]
        );
        for place in PLACES {
            assert!(readable(&root.join(place.name)), "{}", place.name);
        }
        assert!(bring_all_up(&root).is_empty(), "once");
    }

    /// The names are distinct directories and each is the directory its module uses.
    #[test]
    fn the_names_are_the_directories_the_modules_use() {
        let root = Path::new("/data");
        assert_eq!(crate::demo::dir(root), root.join(PLACES[0].name));
        assert_eq!(crate::fx_synthetic::dir(root), root.join(PLACES[1].name));
        let mut names: Vec<_> = PLACES.iter().map(|place| place.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), PLACES.len());
    }

    /// A place that opens a Data Plane under the data root must be in `PLACES`, or a build that
    /// changes the format leaves it unreadable until someone remembers it (旧番号 1641, 旧番号 1654). A line
    /// that opens one by a joined path (`DataPlane::new(&…join(…))`, `…::dir(…)`) is in these
    /// files and no other; a new file with such a line fails here: list the place in `PLACES`
    /// (its `bring_up`) and add the file to `KNOWN`. A line-level check: a path built on an
    /// earlier line is not seen.
    #[test]
    fn every_place_that_opens_a_data_plane_is_listed() {
        // demo.rs and fx_synthetic.rs are the two places; qql.rs only reads the made-up pair's.
        const KNOWN: &[&str] = &["demo.rs", "fx_synthetic.rs", "qql.rs"];
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&src).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            // The code before the file's own tests.
            let code = text.split("#[cfg(test)]").next().unwrap_or("");
            let opens_by_a_path = code.lines().any(|line| {
                let code_line = line.trim_start();
                !code_line.starts_with("//")
                    && code_line.contains("DataPlane::new(")
                    && (code_line.contains(".join(")
                        || code_line.contains("::dir(")
                        || code_line.contains("&dir("))
            });
            if opens_by_a_path {
                found.push(path.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
        found.sort();
        let unknown: Vec<_> = found
            .iter()
            .filter(|name| !KNOWN.contains(&name.as_str()))
            .collect();
        assert!(
            unknown.is_empty(),
            "{unknown:?} opens a Data Plane by a joined path: list the place in places.rs PLACES"
        );
    }
}
