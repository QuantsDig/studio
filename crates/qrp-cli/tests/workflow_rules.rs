//! The workflows (`.github/workflows/`) are read by people other than the owner once the source is
//! public, and run with a token. Two things are stopped here (docs/spec/verification.md §1):
//! a workflow that does not say what its token may do (it then has the repository's default,
//! which may be read and write), and a value typed by whoever starts a run (a branch or tag
//! name, an input) pasted into a script, where a quote in it changes the script. Such a value
//! reaches a script through `env:`. And an action of another repository is named by the commit
//! it is at, not by a tag the other repository can move.

use std::path::{Path, PathBuf};

/// What a person who starts a run (or a pull request) chooses: pasted into a script it can change it.
const TYPED: [&str; 5] = [
    "github.ref_name",
    "github.head_ref",
    "github.event.",
    "inputs.",
    "github.actor",
];

fn workflows() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(".github/workflows");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "yml"))
        .collect();
    found.sort();
    assert!(
        found.len() >= 5,
        "the workflows are not where this test looks"
    );
    found
        .into_iter()
        .map(|path| {
            (
                path.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read_to_string(&path).unwrap(),
            )
        })
        .collect()
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The lines of the scripts: what follows `run: |` (or `run: >`) while it is indented deeper
/// than the `run` key, and a `run: <command>` written on one line.
fn script_lines(text: &str) -> Vec<(usize, &str)> {
    let mut found = Vec::new();
    let mut inside: Option<usize> = None;
    for (number, line) in text.lines().enumerate() {
        if let Some(key) = inside {
            if line.trim().is_empty() || indent(line) > key {
                found.push((number + 1, line));
                continue;
            }
            inside = None;
        }
        let trimmed = line.trim_start().trim_start_matches("- ");
        if let Some(rest) = trimmed.strip_prefix("run:") {
            let rest = rest.trim();
            if rest == "|" || rest == ">" || rest == "|-" || rest == ">-" {
                inside = Some(
                    indent(line)
                        + if line.trim_start().starts_with("- ") {
                            2
                        } else {
                            0
                        },
                );
            } else {
                found.push((number + 1, line));
            }
        }
    }
    found
}

#[test]
fn every_workflow_says_what_its_token_may_do() {
    let missing: Vec<String> = workflows()
        .into_iter()
        .filter(|(_, text)| !text.lines().any(|line| line.starts_with("permissions:")))
        .map(|(name, _)| name)
        .collect();
    assert!(
        missing.is_empty(),
        "no top-level `permissions:` in {missing:?} (its token would have the repository's default)"
    );
}

#[test]
fn a_value_a_person_types_reaches_a_script_through_env() {
    let mut pasted = Vec::new();
    for (name, text) in workflows() {
        for (number, line) in script_lines(&text) {
            if !line.contains("${{") {
                continue;
            }
            for typed in TYPED {
                if line.contains(&format!("${{{{ {typed}"))
                    || line.contains(&format!("${{{{{typed}"))
                {
                    pasted.push(format!("{name}:{number}: {}", line.trim()));
                }
            }
        }
    }
    assert!(
        pasted.is_empty(),
        "a value typed by whoever starts a run is pasted into a script; pass it with `env:`:\n{}",
        pasted.join("\n")
    );
}

#[test]
fn the_scan_sees_a_pasted_value() {
    let text = "jobs:\n  a:\n    steps:\n      - name: x\n        run: |\n          echo '${{ github.ref_name }}'\n      - run: echo ${{ inputs.a }}\n      - name: y\n        env:\n          A: ${{ inputs.a }}\n        run: echo $env:A\n";
    let lines: Vec<usize> = script_lines(text).into_iter().map(|(n, _)| n).collect();
    assert!(lines.contains(&6), "the block of the first run: {lines:?}");
    assert!(lines.contains(&7), "the one-line run: {lines:?}");
    assert!(
        !lines.contains(&10),
        "an env: value is not a script: {lines:?}"
    );
}

#[test]
fn an_action_of_another_repository_is_named_by_its_commit() {
    let mut moving = Vec::new();
    for (name, text) in workflows() {
        for (number, line) in text.lines().enumerate() {
            let Some(rest) = line
                .trim_start()
                .trim_start_matches("- ")
                .strip_prefix("uses:")
            else {
                continue;
            };
            let target = rest.trim();
            if target.starts_with("./") {
                continue;
            }
            let version = target.split('#').next().unwrap().trim();
            let pinned = version
                .rsplit_once('@')
                .is_some_and(|(_, at)| at.len() == 40 && at.chars().all(|c| c.is_ascii_hexdigit()));
            if !pinned {
                moving.push(format!("{name}:{}: {}", number + 1, line.trim()));
            }
        }
    }
    assert!(
        moving.is_empty(),
        "an action is named by a tag or a branch (which its repository can move), not by a commit SHA:\n{}",
        moving.join("\n")
    );
}
