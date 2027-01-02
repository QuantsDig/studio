//! Where the Service's home is (docs/spec/runtime.md §0): the app's own data folder, unless the app of an
//! earlier name left a home beside it, in which case that home is used in place.
//!
//! The folders of the earlier names are found by their shape, not by their spelling: a folder of the app's
//! data folder's parent (the local app data) named `io.github.<owner>.<ending>`, where `<owner>` is one
//! word (GitHub's logins have no dot) and `<ending>` is one of [`ENDINGS`], with a `home` in it. No earlier
//! name is written in this repository, so nothing of who published an earlier build is carried in the tree.
//!
//! Nothing is moved or copied: moving a user's data is a change of storage, and the keys, the
//! Strategies and the settings stay where they are.
//!
//! This file takes nothing from Tauri (the tests run with `rustc --test src/home.rs`).

use std::path::{Path, PathBuf};

/// The endings of the folder names the app had before, the later name first: the app answers the
/// first ending that has a home, and says nothing of the others.
pub const ENDINGS: [&str; 2] = ["quantsdig", "qrp"];

/// What the app writes in its own data folder when its home is in a folder of an earlier name: that
/// folder's path, with no line end. The uninstaller removes a folder of an earlier name only when it is
/// the one written here (`windows/hooks.nsh`), so a folder that only has the shape of one is never removed.
pub const RECORD: &str = "home-in-place";

/// Where the home is, and what was seen on the way.
#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    /// The home the Service uses.
    pub home: PathBuf,
    /// The folder of an earlier name the home is in, when it is (the folder that holds `home`).
    pub in_place: Option<PathBuf>,
    /// Folders of either shape, each with a home, of more than one owner: none is chosen (a home of
    /// another build of the same program, a fork's for one, is not told from this app's own), and the
    /// app starts with a home of its own. Empty when the choice was made.
    pub several: Vec<PathBuf>,
}

/// The `<owner>` (lower case) when `name` is `io.github.<owner>.<ending>`, `<owner>` a word with no
/// dot (the case of the letters is not looked at: the folders of Windows are not).
fn owner_of(name: &str, ending: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    let rest = name.strip_prefix("io.github.")?;
    let owner = rest.strip_suffix(&format!(".{ending}"))?;
    (!owner.is_empty() && !owner.contains('.')).then(|| owner.to_string())
}

/// The folders beside `data` that have the shape of an earlier name and a `home` in them, as
/// (the rank of the ending, the owner in lower case, the folder), in that order. Both shapes are
/// counted together: a home of an earlier name of this app is one `<owner>`'s (the same owner may
/// have both shapes: the later name is taken first), and a second `<owner>` with a home, whatever
/// the shape, is another build's (a fork's, say), which is not told from this app's own: none is
/// chosen.
fn with_home_beside(data: &Path, beside: &Path) -> Vec<(usize, String, PathBuf)> {
    let own = data.file_name();
    let folders: Vec<PathBuf> = std::fs::read_dir(beside)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().as_os_str() != own.unwrap_or_default())
        .map(|entry| entry.path())
        .collect();
    let mut with_home: Vec<(usize, String, PathBuf)> = Vec::new();
    for folder in &folders {
        let Some(name) = folder.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        for (rank, ending) in ENDINGS.iter().enumerate() {
            if let Some(owner) = owner_of(name, ending)
                && folder.join("home").is_dir()
            {
                with_home.push((rank, owner, folder.clone()));
            }
        }
    }
    with_home.sort();
    with_home
}

/// The Service's home for the app whose own data folder is `data`.
pub fn home_in(data: &Path) -> Found {
    let here = data.join("home");
    let found = |in_place: Option<PathBuf>, several: Vec<PathBuf>| Found {
        home: here.clone(),
        in_place,
        several,
    };
    // A home of its own is the one used, whatever lies beside it.
    if here.exists() {
        return found(None, Vec::new());
    }
    let Some(beside) = data.parent() else {
        return found(None, Vec::new());
    };
    let mut with_home = with_home_beside(data, beside);
    let mut owners: Vec<&str> = with_home
        .iter()
        .map(|(_, owner, _)| owner.as_str())
        .collect();
    owners.sort_unstable();
    owners.dedup();
    match owners.len() {
        0 => found(None, Vec::new()),
        1 => {
            let folder = with_home.remove(0).2;
            Found {
                home: folder.join("home"),
                in_place: Some(folder),
                several: Vec::new(),
            }
        }
        _ => {
            let mut several: Vec<PathBuf> =
                with_home.into_iter().map(|(_, _, folder)| folder).collect();
            several.sort();
            found(None, several)
        }
    }
}

/// The note of [`write_several`]: its file name. It stays in the app's own data folder after the start that wrote it.
pub const SEVERAL_NOTE: &str = "several-homes.txt";

/// The folders the screen says it cannot choose between, on a start after the one that found them:
/// the app has a home of its own (so [`home_in`] looks no further), the note of the start that
/// found several is there, and folders of more than one owner with a home are still beside it.
/// Nothing is read of them, moved or written. Empty on any other start (no note, no home of its
/// own yet, or the folders were taken away).
pub fn undecided(data: &Path) -> Vec<PathBuf> {
    if !data.join(SEVERAL_NOTE).is_file() || !data.join("home").is_dir() {
        return Vec::new();
    }
    let Some(beside) = data.parent() else {
        return Vec::new();
    };
    let with_home = with_home_beside(data, beside);
    let mut owners: Vec<&str> = with_home
        .iter()
        .map(|(_, owner, _)| owner.as_str())
        .collect();
    owners.sort_unstable();
    owners.dedup();
    if owners.len() < 2 {
        return Vec::new();
    }
    let mut folders: Vec<PathBuf> = with_home.into_iter().map(|(_, _, folder)| folder).collect();
    folders.sort();
    folders
}

/// What the app tells the Service (`QUANTSDIG_HOMES_UNDECIDED`): the names of the folders (not their
/// paths: the path holds the person's name on Windows), joined by `|`, which no folder name has.
pub fn told_to_service(folders: &[PathBuf]) -> String {
    folders
        .iter()
        .filter_map(|folder| folder.file_name().and_then(|name| name.to_str()))
        .collect::<Vec<_>>()
        .join("|")
}

/// Writes down (or takes away) where the home is in place: [`RECORD`] in `data`.
pub fn record(data: &Path, found: &Found) -> std::io::Result<()> {
    let file = data.join(RECORD);
    // Only the name of the folder is written, not the path: the folder is always one of the local
    // app data, and the name (`io.github.<owner>.<ending>`) is ASCII where the path may not be
    // (the user's name in it), which the uninstaller (NSIS reads a file as the system's code
    // page) could not compare. A name that is not ASCII is not written: no record, nothing removed.
    let name = found
        .in_place
        .as_deref()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .filter(|name| name.is_ascii());
    match name {
        Some(name) => {
            std::fs::create_dir_all(data)?;
            std::fs::write(file, name.as_bytes())
        }
        None => match std::fs::remove_file(file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
    }
}

/// Writes `several-homes.txt` in `dir` (the app's own data folder): the note, then the folders, one to
/// a line. The folder is made first: on a first start it is not there yet, and the write failed
/// without a word (seen 2026-12-29 on Windows, 旧PR 2314).
pub fn write_several(dir: &Path, note: &str, folders: &[String]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(
        dir.join(SEVERAL_NOTE),
        format!("{note}\r\n{}\r\n", folders.join("\r\n")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for a test, and the app's data folder in it (not made).
    fn local_data(label: &str) -> (PathBuf, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("quantsdig-home-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let data = root.join("io.github.quantsdig.studio");
        (root, data)
    }

    fn make_home(root: &Path, folder: &str) -> PathBuf {
        let home = root.join(folder).join("home");
        std::fs::create_dir_all(&home).unwrap();
        home
    }

    #[test]
    fn a_first_install_has_its_home_in_its_own_data() {
        let (root, data) = local_data("first");
        // Folders that only look a little like an earlier name are not one.
        for other in [
            "io.github.alice.other",
            "io.github.a.b.quantsdig",
            "io.github..quantsdig",
            "github.alice.quantsdig",
            "io.github.quantsdig",
        ] {
            make_home(&root, other);
        }
        assert_eq!(
            home_in(&data),
            Found {
                home: data.join("home"),
                in_place: None,
                several: vec![]
            }
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_install_of_an_earlier_name_keeps_its_home_where_it_is() {
        for (ending, other_ending) in [("quantsdig", "qrp"), ("qrp", "quantsdig")] {
            let (root, data) = local_data(ending);
            let folder = format!("io.github.alice.{ending}");
            let home = make_home(&root, &folder);
            // A folder of the other ending that has no home does not matter.
            std::fs::create_dir_all(root.join(format!("io.github.alice.{other_ending}"))).unwrap();
            let found = home_in(&data);
            assert_eq!(found.home, home);
            assert_eq!(found.in_place, Some(root.join(&folder)));
            assert!(found.several.is_empty());
            assert!(!data.join("home").exists(), "nothing is made or moved");
            std::fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn the_letters_of_the_name_are_not_looked_at_in_their_case() {
        let (root, data) = local_data("case");
        let home = make_home(&root, "IO.GitHub.Alice.QuantsDig");
        assert_eq!(home_in(&data).home, home);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_later_name_is_taken_before_the_one_before_it() {
        let (root, data) = local_data("order");
        make_home(&root, "io.github.alice.qrp");
        let later = make_home(&root, "io.github.alice.quantsdig");
        assert_eq!(home_in(&data).home, later);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_home_of_its_own_is_the_one_used() {
        let (root, data) = local_data("own");
        make_home(&root, "io.github.alice.quantsdig");
        std::fs::create_dir_all(data.join("home")).unwrap();
        assert_eq!(
            home_in(&data),
            Found {
                home: data.join("home"),
                in_place: None,
                several: vec![]
            }
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn two_homes_of_one_shape_are_not_chosen_between() {
        let (root, data) = local_data("several");
        make_home(&root, "io.github.alice.quantsdig");
        make_home(&root, "io.github.bob.quantsdig");
        // The one of the ending before is no way out: it is listed with them, and not taken.
        make_home(&root, "io.github.carol.qrp");
        let found = home_in(&data);
        assert_eq!(found.home, data.join("home"));
        assert_eq!(found.in_place, None);
        assert_eq!(
            found.several,
            vec![
                root.join("io.github.alice.quantsdig"),
                root.join("io.github.bob.quantsdig"),
                root.join("io.github.carol.qrp")
            ]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_place_is_written_down_only_while_the_home_is_in_place() {
        let (root, data) = local_data("record");
        make_home(&root, "io.github.alice.quantsdig");
        let found = home_in(&data);
        record(&data, &found).unwrap();
        let written = std::fs::read_to_string(data.join(RECORD)).unwrap();
        // The name of the folder only, in ASCII, with no line end.
        assert_eq!(written, "io.github.alice.quantsdig");
        assert!(!written.contains('\n'), "no line end");
        // A home of its own later: the record goes.
        std::fs::create_dir_all(data.join("home")).unwrap();
        record(&data, &home_in(&data)).unwrap();
        assert!(!data.join(RECORD).exists());
        // And taking away what is not there is no failure.
        record(&data, &home_in(&data)).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_name_that_is_not_ascii_is_not_written_down() {
        let (root, data) = local_data("record-ascii");
        make_home(&root, "io.github.alicé.quantsdig");
        let found = home_in(&data);
        assert!(found.in_place.is_some());
        record(&data, &found).unwrap();
        assert!(!data.join(RECORD).exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn homes_of_two_owners_are_not_chosen_between_whatever_their_shapes() {
        let (root, data) = local_data("mixed");
        // Another owner's, of the later shape, and one of the earlier shape: neither is taken.
        make_home(&root, "io.github.bob.quantsdig");
        make_home(&root, "io.github.alice.qrp");
        let found = home_in(&data);
        assert_eq!(found.in_place, None);
        assert_eq!(found.home, data.join("home"));
        assert_eq!(found.several.len(), 2);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_two_shapes_of_one_owner_are_one_choice() {
        let (root, data) = local_data("one-owner");
        make_home(&root, "io.github.alice.qrp");
        make_home(&root, "io.github.Alice.quantsdig");
        let found = home_in(&data);
        assert_eq!(found.in_place, Some(root.join("io.github.Alice.quantsdig")));
        assert!(found.several.is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_folders_are_said_again_on_a_later_start_only_while_several_are_still_there() {
        let (root, data) = local_data("undecided");
        make_home(&root, "io.github.alice.quantsdig");
        make_home(&root, "io.github.bob.qrp");
        // The first start: no home of its own yet, and no note: nothing is told on the later-start path.
        assert!(undecided(&data).is_empty());
        let first = home_in(&data);
        assert_eq!(first.several.len(), 2);
        write_several(&data, "note", &[]).unwrap();
        // The Service made its home: the next start sees a home of its own and `home_in` says nothing.
        std::fs::create_dir_all(data.join("home")).unwrap();
        assert!(home_in(&data).several.is_empty());
        let later = undecided(&data);
        assert_eq!(
            later,
            vec![
                root.join("io.github.alice.quantsdig"),
                root.join("io.github.bob.qrp")
            ]
        );
        assert_eq!(
            told_to_service(&later),
            "io.github.alice.quantsdig|io.github.bob.qrp"
        );
        // One is taken away: the folders of one owner are one choice, and nothing is said.
        std::fs::remove_dir_all(root.join("io.github.bob.qrp")).unwrap();
        assert!(undecided(&data).is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn taking_the_note_away_ends_it_from_the_next_start_and_no_folder_is_needed_gone() {
        let (root, data) = local_data("undecided-end");
        make_home(&root, "io.github.alice.quantsdig");
        make_home(&root, "io.github.alice.qrp");
        make_home(&root, "io.github.bob.qrp");
        write_several(&data, "note", &[]).unwrap();
        std::fs::create_dir_all(data.join("home")).unwrap();
        assert_eq!(undecided(&data).len(), 3);
        // Only the note is deleted: the next start tells nothing, and has nothing to write it again for.
        std::fs::remove_file(data.join(SEVERAL_NOTE)).unwrap();
        assert!(undecided(&data).is_empty());
        assert!(home_in(&data).several.is_empty());
        assert_eq!(told_to_service(&undecided(&data)), "");
        assert!(root.join("io.github.bob.qrp/home").is_dir());
        // With the note: two folders of one owner are one choice (the word after `io.github.` is the same).
        write_several(&data, "note", &[]).unwrap();
        std::fs::rename(root.join("io.github.bob.qrp"), root.join("moved")).unwrap();
        assert!(undecided(&data).is_empty());
        // The home in use stays the app's own either way.
        assert_eq!(home_in(&data).home, data.join("home"));
        assert_eq!(home_in(&data).in_place, None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn nothing_is_said_of_earlier_folders_when_the_app_never_found_several() {
        let (root, data) = local_data("undecided-none");
        make_home(&root, "io.github.alice.quantsdig");
        make_home(&root, "io.github.bob.qrp");
        // A home of its own and two folders beside it, but no note of a start that found several
        // (the person set it up so): not said.
        std::fs::create_dir_all(data.join("home")).unwrap();
        assert!(undecided(&data).is_empty());
        // No home of its own: the same.
        let (root2, data2) = local_data("undecided-nohome");
        make_home(&root2, "io.github.alice.quantsdig");
        make_home(&root2, "io.github.bob.qrp");
        write_several(&data2, "note", &[]).unwrap();
        assert!(undecided(&data2).is_empty());
        // One folder, or none: nothing.
        let (root3, data3) = local_data("undecided-one");
        make_home(&root3, "io.github.alice.quantsdig");
        write_several(&data3, "note", &[]).unwrap();
        std::fs::create_dir_all(data3.join("home")).unwrap();
        assert!(undecided(&data3).is_empty());
        for root in [root, root2, root3] {
            std::fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn nothing_is_moved_or_changed_by_looking_again() {
        let (root, data) = local_data("untouched");
        let a = make_home(&root, "io.github.alice.quantsdig");
        let b = make_home(&root, "io.github.bob.quantsdig");
        std::fs::write(a.join("keep.txt"), b"alice").unwrap();
        std::fs::write(b.join("keep.txt"), b"bob").unwrap();
        write_several(&data, "note", &[]).unwrap();
        std::fs::create_dir_all(data.join("home")).unwrap();
        let before = std::fs::read(a.join("keep.txt")).unwrap();
        let listing = |dir: &Path| {
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        let (beside, mine) = (listing(&root), listing(&data));
        for _ in 0..3 {
            let _ = undecided(&data);
            let _ = home_in(&data);
        }
        assert_eq!(listing(&root), beside);
        assert_eq!(listing(&data), mine);
        assert_eq!(std::fs::read(a.join("keep.txt")).unwrap(), before);
        assert_eq!(std::fs::read(b.join("keep.txt")).unwrap(), b"bob");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_note_of_several_homes_is_written_where_the_data_folder_is_not_yet() {
        let (root, data) = local_data("note");
        assert!(!data.exists());
        let folders = vec!["a".to_string(), "b".to_string()];
        write_several(&data, "note", &folders).unwrap();
        let written = std::fs::read_to_string(data.join("several-homes.txt")).unwrap();
        assert_eq!(written, "note\r\na\r\nb\r\n");
        // And again, with the folder there.
        write_several(&data, "note", &folders).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }
}
