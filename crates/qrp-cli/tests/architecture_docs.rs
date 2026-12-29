//! The Spec (docs/spec/), the architecture notes (docs/architecture/) and AGENTS.md name
//! files and items of this repository; a path or an item that is no longer there is a text
//! gone stale, and this stops it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const ROOTS: [&str; 7] = [
    "crates/",
    "docs/",
    "frontend/",
    "desktop/",
    "scripts/",
    "examples/",
    "proofs/",
];

/// What a build makes: named by the texts, and not in the repository.
const BUILT: [&str; 2] = ["frontend/dist/", "desktop/dist/"];

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// What stands between backticks, in turn.
fn quoted(text: &str) -> impl Iterator<Item = &str> {
    text.split('`').skip(1).step_by(2)
}

fn of_a_path(piece: &str) -> bool {
    !piece.is_empty()
        && piece
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./-".contains(c))
}

/// The paths a text names: what stands between backticks and begins with one of the
/// repository's directories, and the targets of its relative links (without the `#part`).
/// A piece with a placeholder in it (`docs/skills/<name>/SKILL.md`) is not a path.
fn named(text: &str) -> Vec<(bool, String)> {
    let mut paths = Vec::new();
    for piece in quoted(text) {
        if ROOTS.iter().any(|root| piece.starts_with(root)) && of_a_path(piece) {
            paths.push((false, piece.to_owned()));
        }
    }
    for piece in text.split("](").skip(1) {
        let target = piece.split(')').next().unwrap_or_default();
        let target = target.split('#').next().unwrap_or_default();
        if of_a_path(target) {
            paths.push((true, target.to_owned()));
        }
    }
    paths
}

/// The items a text names by their crate: `qrp_data::memory`, `qrp_qql::tried::Ledger`.
fn items(text: &str) -> Vec<&str> {
    quoted(text)
        .map(|piece| piece.trim_end_matches("()"))
        .filter(|piece| {
            piece.starts_with("qrp_")
                && piece.contains("::")
                && piece.split("::").all(|part| {
                    !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                })
        })
        .collect()
}

fn texts() -> Vec<PathBuf> {
    let mut texts = vec![repository().join("AGENTS.md")];
    for dir in ["docs/spec", "docs/architecture"] {
        texts.extend(
            std::fs::read_dir(repository().join(dir))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.extension().is_some_and(|e| e == "md")),
        );
    }
    texts.sort();
    texts
}

/// Every word of the Rust sources under `dir`.
fn words(dir: &Path, into: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if !path.ends_with("target") {
                words(&path, into);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            let source = std::fs::read_to_string(&path).unwrap();
            into.extend(
                source
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .filter(|word| !word.is_empty())
                    .map(str::to_owned),
            );
        }
    }
}

#[test]
fn the_files_the_texts_name_are_there() {
    let texts = texts();
    for expected in ["AGENTS.md", "spec/README.md", "architecture/README.md"] {
        assert!(texts.iter().any(|text| text.ends_with(expected)));
    }
    let mut missing = Vec::new();
    let mut seen = 0;
    for text in &texts {
        let dir = text.parent().unwrap();
        for (relative, path) in named(&std::fs::read_to_string(text).unwrap()) {
            seen += 1;
            let at = if relative {
                dir.join(&path)
            } else {
                repository().join(&path)
            };
            if !at.exists() && !BUILT.contains(&path.as_str()) {
                missing.push(format!("{}: {path}", text.display()));
            }
        }
    }
    assert!(seen > 500, "{seen}");
    assert!(missing.is_empty(), "{missing:#?}");
}

#[test]
fn the_items_the_texts_name_by_their_crate_are_there() {
    let mut known = BTreeSet::new();
    words(&repository().join("crates"), &mut known);
    let mut missing = Vec::new();
    let mut seen = 0;
    for text in &texts() {
        for item in items(&std::fs::read_to_string(text).unwrap()) {
            seen += 1;
            // The crate, by its directory; the rest, as words of the sources.
            let mut parts = item.split("::");
            let krate = parts.next().unwrap().replace('_', "-");
            if !repository().join("crates").join(&krate).is_dir()
                || parts.any(|part| !known.contains(part))
            {
                missing.push(format!("{}: {item}", text.display()));
            }
        }
    }
    assert!(seen > 20, "{seen}");
    assert!(missing.is_empty(), "{missing:#?}");
}

#[test]
fn the_paths_and_items_of_a_text_are_found() {
    let text = "see `crates/a/src/b.rs` and `Scheduler`, [x](../spec/data.md#4) and \
                [y](https://example.invalid/z), `docs/spec/`, `docs/skills/<name>/SKILL.md`, \
                f[i](引数), `qrp_data::memory`, `qrp_qql::tried::Ledger::rows()`, `qrp_x::`";
    assert_eq!(
        named(text),
        [
            (false, "crates/a/src/b.rs".to_owned()),
            (false, "docs/spec/".to_owned()),
            (true, "../spec/data.md".to_owned()),
        ]
    );
    assert_eq!(
        items(text),
        ["qrp_data::memory", "qrp_qql::tried::Ledger::rows"]
    );
}

/// A crate of the workspace the table of `layers.md` leaves out, and a row of the table that is no
/// member of the workspace, each with its reason (none today: a crate added or taken out without
/// the text is a text gone stale). A line here that no longer applies is itself refused.
const NOT_IN_THE_TABLE: [(&str, &str); 0] = [];
const NOT_A_MEMBER: [(&str, &str); 0] = [];

/// The members of the workspace as `cargo metadata` gives them, by the directory of each one
/// relative to the repository, with the `qrp-*` crates each uses in `[dependencies]` (the
/// platform tables of them too, not `[dev-dependencies]` or `[build-dependencies]`). The root
/// `Cargo.toml`'s `members`, with its globs, `exclude` and anything the manifest says otherwise,
/// are read by cargo, not by splitting the text.
fn workspace() -> std::collections::BTreeMap<String, (String, BTreeSet<String>)> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = std::process::Command::new(cargo)
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--offline",
        ])
        .current_dir(repository())
        .output()
        .expect("cargo metadata");
    assert!(
        output.status.success(),
        "cargo metadata: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    // The root and the manifests are both what cargo says, so that they are written alike (a root
    // made by `canonicalize` is, on Windows, an extended-length path the manifests' are not).
    let root = PathBuf::from(metadata["workspace_root"].as_str().expect("workspace_root"));
    let ids: BTreeSet<&str> = metadata["workspace_members"]
        .as_array()
        .expect("workspace_members")
        .iter()
        .filter_map(|id| id.as_str())
        .collect();
    let mut crates = std::collections::BTreeMap::new();
    for package in metadata["packages"].as_array().expect("packages") {
        if !package["id"].as_str().is_some_and(|id| ids.contains(id)) {
            continue;
        }
        let name = package["name"].as_str().unwrap().to_owned();
        let manifest = PathBuf::from(package["manifest_path"].as_str().unwrap());
        let directory = manifest.parent().unwrap();
        let directory = directory
            .strip_prefix(&root)
            .unwrap_or_else(|_| panic!("{directory:?} is outside the repository"))
            .to_string_lossy()
            .replace('\\', "/");
        let uses = package["dependencies"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["kind"].is_null())
            .filter_map(|d| d["name"].as_str())
            .filter(|used| used.starts_with("qrp-") && *used != name)
            .map(str::to_owned)
            .collect();
        crates.insert(name, (directory, uses));
    }
    crates
}

/// The directories the table of section 1.2 of `layers.md` names: the first cell of a row, in
/// backticks.
fn crates_of_the_table(layers: &str) -> BTreeSet<String> {
    let section = layers
        .split("\n## 1.2")
        .nth(1)
        .expect("the section 1.2 of layers.md");
    let section = section.split("\n## ").next().unwrap_or(section);
    section
        .lines()
        .filter_map(|line| line.strip_prefix("| `"))
        .filter_map(|rest| rest.split('`').next())
        .map(str::to_owned)
        .collect()
}

#[test]
fn the_table_of_crates_is_read_as_it_is_written() {
    let layers = "# x\n\n## 1.1 a\n| `crates/not-this` | 1 |\n\n## 1.2 b\n\n| crate | n |\n| --- | --- |\n\
        | `crates/a` | 1 |\n| `tools/b` | 2 |\n\nprose with `crates/c`\n\n## 1.3 c\n| `crates/after` | 3 |\n";
    let table: Vec<String> = crates_of_the_table(layers).into_iter().collect();
    assert_eq!(table, ["crates/a", "tools/b"]);
}

#[test]
fn the_crates_of_the_workspace_are_the_ones_layers_md_draws() {
    let crates = workspace();
    let layers = std::fs::read_to_string(repository().join("docs/architecture/layers.md")).unwrap();
    let readme = std::fs::read_to_string(repository().join("docs/architecture/README.md")).unwrap();
    // The figure's nodes (`id["qrp-x<br/>…"]`) and edges (`a --> b`).
    let mut ids = std::collections::BTreeMap::new();
    let mut edges = BTreeSet::new();
    for line in layers.lines().map(str::trim) {
        if let Some((id, rest)) = line.split_once("[\"qrp-") {
            if !id.contains(' ') && !id.is_empty() {
                let name = format!("qrp-{}", rest.split("<br/>").next().unwrap());
                ids.insert(id.to_owned(), name);
            }
        } else if let Some((from, to)) = line.split_once(" --> ") {
            edges.insert((from.to_owned(), to.to_owned()));
        }
    }
    let drawn: BTreeSet<(String, String)> = edges
        .iter()
        .map(|(from, to)| (ids[from].clone(), ids[to].clone()))
        .collect();
    let real: BTreeSet<(String, String)> = crates
        .iter()
        .flat_map(|(name, (_, uses))| uses.iter().map(|used| (name.clone(), used.clone())))
        .collect();
    assert_eq!(
        ids.values().cloned().collect::<BTreeSet<_>>(),
        crates.keys().cloned().collect::<BTreeSet<_>>(),
        "the crates of the figure of docs/architecture/layers.md and the workspace's members"
    );
    assert_eq!(
        drawn, real,
        "the figure's edges of docs/architecture/layers.md and the crates' `[dependencies]`"
    );
    // The members (read by cargo) and the rows of the table of 1.2 are the same set, both ways,
    // except for what `NOT_IN_THE_TABLE` / `NOT_A_MEMBER` list with a reason; and the count the
    // README gives is the number of members.
    let members: BTreeSet<String> = crates
        .values()
        .map(|(directory, _)| directory.clone())
        .collect();
    assert!(!members.is_empty(), "cargo gave no member of the workspace");
    let table = crates_of_the_table(&layers);
    assert!(!table.is_empty(), "no row in the table of layers.md");
    let excused = |list: &[(&str, &str)], path: &String| list.iter().any(|(p, _)| p == path);
    let missing: Vec<&String> = members
        .iter()
        .filter(|m| !table.contains(*m) && !excused(&NOT_IN_THE_TABLE, m))
        .collect();
    let extra: Vec<&String> = table
        .iter()
        .filter(|t| !members.contains(*t) && !excused(&NOT_A_MEMBER, t))
        .collect();
    assert!(
        missing.is_empty(),
        "members of the workspace not in the table of layers.md: {missing:?}"
    );
    assert!(
        extra.is_empty(),
        "rows of the table of layers.md that are no member of the workspace: {extra:?}"
    );
    // An exception that no longer holds (the crate is in the table now, or is gone) is refused.
    for (path, reason) in NOT_IN_THE_TABLE {
        assert!(
            members.contains(path) && !table.contains(path) && !reason.is_empty(),
            "{path}: not an exception any more"
        );
    }
    for (path, reason) in NOT_A_MEMBER {
        assert!(
            table.contains(path) && !members.contains(path) && !reason.is_empty(),
            "{path}: not an exception any more"
        );
    }
    let counted = members.len() - NOT_IN_THE_TABLE.len();
    assert!(
        readme.contains(&format!("Rust の{counted}つの crate")),
        "docs/architecture/README.md says another number of crates than the {counted} of the workspace"
    );
}
