//! `scripts/check.sh` runs the tests that read the feature `handed-out` a second time, in the
//! build handed out to other people: the tests its filter names (`-E 'test(...) | ...'`), in the
//! targets it names (`--bin quantsdig`, `--test <file>`), so that the tests of the whole package
//! are not built and run twice. A test that reads the feature (`cfg!(feature = "handed-out")` or
//! `shut::HANDED_OUT`), or that touches a feature of `docs/release/shut.json` (its `import`, its
//! `/api/` door, its assets), and that filter does not select would only ever run in the build of
//! one's own machine, where nothing is shut: this scan reads the filter out of `scripts/check.sh`
//! and stops it. (Whole files were measured instead and are too slow: see the PR of this test.)

use std::fs;
use std::path::{Path, PathBuf};

/// What the second run of `scripts/check.sh` selects: the targets (`--test <file>`; the binary's
/// own tests, `--bin quantsdig`, are the ones of `src/`) and the name pieces of its filter
/// (`test(piece)`, which selects the tests whose name holds the piece).
fn second_run() -> (Vec<String>, Vec<String>) {
    let script = fs::read_to_string(package().join("../../scripts/check.sh")).unwrap();
    let line = script
        .lines()
        .find(|l| {
            l.trim_start().starts_with("step cargo nextest run")
                && l.contains("--features handed-out")
        })
        .expect("scripts/check.sh has no second run with `--features handed-out`");
    let words: Vec<&str> = line.split_whitespace().collect();
    let targets: Vec<String> = words
        .windows(2)
        .filter(|w| w[0] == "--test")
        .map(|w| w[1].to_owned())
        .collect();
    let filter = line
        .split("-E")
        .nth(1)
        .expect("the second run has no filter");
    let pieces: Vec<String> = filter
        .split("test(")
        .skip(1)
        .filter_map(|p| p.split(')').next())
        .map(str::to_owned)
        .collect();
    (targets, pieces)
}

fn package() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The tests of a file with their bodies: `(name, body)`, found as `#[test]` then `fn`, the
/// body being the braces that follow.
fn tests_of(text: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("#[test]") {
        rest = &rest[at + "#[test]".len()..];
        let Some(f) = rest.find("fn ") else { break };
        let after = &rest[f + 3..];
        let name: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        let Some(open) = after.find('{') else { break };
        let mut depth = 0usize;
        let mut end = open;
        for (i, c) in after[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + i;
                        break;
                    }
                }
                _ => {}
            }
        }
        found.push((name, after[open..=end].to_owned()));
        rest = &after[end..];
    }
    found
}

/// What a test of this package says that a shut feature is in play in it: the ones of
/// `docs/release/shut.json` (`import <name> `, `/api/<first segment>`, the names of assets).
fn shut_marks() -> Vec<String> {
    let list: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(package().join("../../docs/release/shut.json")).unwrap(),
    )
    .unwrap();
    let mut marks = Vec::new();
    for entry in list["shut"].as_array().unwrap() {
        let strings = |key: &str| -> Vec<String> {
            entry[key]
                .as_array()
                .map(|all| {
                    all.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        for import in strings("imports") {
            marks.push(format!("import {import} "));
        }
        for api in strings("api") {
            marks.push(format!("/api/{api}"));
        }
        marks.extend(strings("assets"));
    }
    marks
}

#[test]
fn a_test_that_reads_or_touches_a_shut_feature_is_selected_by_the_second_run_of_check_sh() {
    let (targets, pieces) = second_run();
    assert!(
        !pieces.is_empty(),
        "the filter of the second run names no test"
    );
    let marks = shut_marks();
    let mut files = Vec::new();
    rust_files(&package().join("src"), &mut files);
    rust_files(&package().join("tests"), &mut files);
    let mut outside = Vec::new();
    let mut reading = 0;
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        for (name, body) in tests_of(&text) {
            let reads = body.contains("feature = \"handed-out\"") || body.contains("HANDED_OUT");
            let touches = marks.iter().any(|m| body.contains(m.as_str()));
            if !(reads || touches) {
                continue;
            }
            let rel = file
                .strip_prefix(package())
                .unwrap()
                .to_string_lossy()
                // `src/shut.rs` is looked for as written with slashes, on Windows too.
                .replace('\\', "/");
            // This scan names the feature and the marks in order to look for them.
            if rel.ends_with("handed_out_tests.rs") {
                continue;
            }
            reading += 1;
            // `test(piece)` selects by the whole name of a test: the module path (the file
            // `src/shut.rs` is the module `shut`) and the function name.
            let module = rel
                .strip_prefix("src/")
                .map(|m| m.trim_end_matches(".rs").replace('/', "::"))
                .unwrap_or_default();
            let selected = pieces
                .iter()
                .any(|p| name.contains(p.as_str()) || module.contains(p.as_str()));
            let built = match rel.strip_prefix("tests/") {
                Some(t) => targets.iter().any(|x| t == format!("{x}.rs")),
                None => true, // the binary's own tests
            };
            if !(selected && built) {
                outside.push(format!("{rel}: {name}"));
            }
        }
    }
    // The scan itself finds what it is looking for.
    assert!(
        reading >= 4,
        "the scan found {reading} tests that read or touch a shut feature"
    );
    assert!(
        outside.is_empty(),
        "tests that read the feature `handed-out` or touch a feature of docs/release/shut.json and that the \
         second run of scripts/check.sh does not select (add a piece of the name to its filter \
         `-E 'test(...) | ...'`, or the file as `--test <file>`): {outside:?}"
    );
}
