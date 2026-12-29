//! The files that run a Strategy's rules (compile it, evaluate its roles, decide its Exit,
//! run the day loop), each against the test that makes it agree with the others.
//!
//! A rule of the DSL is carried by more than one path (the Preview, the sweep, a Paper, an
//! operation, `instruments`, `portfolio`, `exit_return`, today's judgement). A fix that
//! reaches one path and not the others is the commonest way for this engine to be wrong
//! (the past fixes of K37, of the exits, of the stages). This test keeps the list of those
//! files in one place, and stops a new one from being added unlisted: a file that runs rules
//! is either `COVERED` by a named test (that exists), or in `GAPS` with the reason, which is
//! the list of what is not yet compared against the others.
//!
//! The list is found by a text search of the sources before their `#[cfg(test)]` part for
//! the names of the entry points below; a path that reaches the rules by another way is
//! added to `ENTRY_POINTS` with it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// What a file names when it compiles a Strategy, evaluates its roles, decides an Exit or
/// runs the engine over a period.
const ENTRY_POINTS: [&str; 8] = [
    "Strategy::compile",
    "ExitRule",
    "ExitCells",
    "Engine::new(",
    "preview_versions(",
    "preview_sets(",
    "preview_window_sets(",
    "advance_run(",
];

/// (file, the test file, the test's name): the generated strategies (or exits) run this way
/// and the results are compared with the other ways, or with the engine's round trip.
const COVERED: [(&str, &str, &str); 13] = [
    (
        "crates/qrp-strategy/src/preview.rs",
        "crates/qrp-strategy/tests/expression_paths.rs",
        "every_generated_strategy_runs_every_way_and_the_ways_agree",
    ),
    (
        "crates/qrp-strategy/src/trading.rs",
        "crates/qrp-strategy/tests/expression_paths.rs",
        "every_generated_strategy_runs_every_way_and_the_ways_agree",
    ),
    (
        "crates/qrp-strategy/src/operation.rs",
        "crates/qrp-strategy/tests/expression_paths.rs",
        "every_generated_strategy_runs_every_way_and_the_ways_agree",
    ),
    (
        "crates/qrp-strategy/src/exit_rule.rs",
        "crates/qrp-qql/tests/exit.rs",
        "generated_exits_are_the_previews_round_trip_or_refused",
    ),
    (
        "crates/qrp-qql/src/exit.rs",
        "crates/qrp-qql/tests/exit.rs",
        "generated_exits_are_the_previews_round_trip_or_refused",
    ),
    (
        "crates/qrp-cli/src/strategies.rs",
        "crates/qrp-cli/tests/strategy_api.rs",
        "an_exit_held_that_reads_no_position_runs_every_way_a_run_is_made",
    ),
    (
        "crates/qrp-qql/src/instruments.rs",
        "crates/qrp-qql/tests/instruments.rs",
        "generated_strategies_trade_alike_on_the_direct_path_and_the_engines",
    ),
    (
        "crates/qrp-qql/src/portfolio.rs",
        "crates/qrp-qql/tests/portfolio.rs",
        "generated_strategies_run_every_window_as_the_preview_of_its_days",
    ),
    (
        "crates/qrp-qql/src/cross_check.rs",
        "crates/qrp-qql/tests/instruments.rs",
        "generated_strategies_are_lit_where_the_engines_decisions_say",
    ),
    (
        "crates/qrp-qql/src/exit_notes.rs",
        "crates/qrp-qql/tests/exit.rs",
        "generated_exits_are_the_previews_first_lot_where_the_preview_adds",
    ),
    (
        "crates/qrp-qql/src/query.rs",
        "crates/qrp-qql/tests/exit.rs",
        "generated_exits_are_the_previews_round_trip_or_refused",
    ),
    (
        "crates/qrp-strategy/src/judge.rs",
        "crates/qrp-strategy/tests/derived.rs",
        "generated_judgements_from_the_stored_states_are_the_backtests_last_day",
    ),
    (
        "crates/qrp-cli/src/worker.rs",
        "crates/qrp-cli/src/worker.rs",
        "the_compute_advances_a_trading_and_an_operation_whose_exit_held_reads_no_position",
    ),
];

/// (file, why it is not compared against the other paths yet). Each is a place the next
/// generated comparison is to reach; a file leaves this list by moving to `COVERED`.
const GAPS: [(&str, &str); 1] = [(
    "crates/qrp-cli/src/derived.rs",
    "compiles the saved Strategies to bring their stored states up (the judgement from stored states is compared with the backtest on generated forms in `qrp-strategy/tests/derived.rs`, whose items are made in the test, not by this file)",
)];

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The part of a source before its first `#[cfg(test)]` (the tests of a file stand last).
fn before_tests(text: &str) -> &str {
    let at = text
        .lines()
        .scan(0usize, |pos, line| {
            let start = *pos;
            *pos += line.len() + 1;
            Some((start, line))
        })
        .find(|(_, line)| line.trim_start().starts_with("#[cfg(test)]"))
        .map(|(start, _)| start);
    &text[..at.unwrap_or(text.len())]
}

/// The files of `crates/*/src` that name an entry point, relative to the repository.
fn files_that_run_rules() -> BTreeSet<String> {
    let root = repository();
    let mut found = BTreeSet::new();
    let mut crates: Vec<_> = std::fs::read_dir(root.join("crates"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    crates.sort();
    for krate in crates {
        let src = krate.join("src");
        if !src.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        sources(&src, &mut files);
        for file in files {
            // A crate's `lib.rs` names the entry points to re-export them; nothing runs in it.
            if file.file_name().is_some_and(|name| name == "lib.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap();
            let body = before_tests(&text);
            if ENTRY_POINTS.iter().any(|p| body.contains(p)) {
                let relative = file.strip_prefix(&root).unwrap();
                found.insert(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    found
}

#[test]
fn every_file_that_runs_rules_is_covered_or_listed_as_a_gap() {
    let found = files_that_run_rules();
    let listed: BTreeSet<String> = COVERED
        .iter()
        .map(|(f, _, _)| f.to_string())
        .chain(GAPS.iter().map(|(f, _)| f.to_string()))
        .collect();
    let unlisted: Vec<_> = found.difference(&listed).collect();
    assert!(
        unlisted.is_empty(),
        "these files run a Strategy's rules and are in neither COVERED nor GAPS of \
         crates/qrp-cli/tests/rule_paths.rs: {unlisted:?}. Compare the new path with the \
         others (crates/qrp-strategy/tests/expression_paths.rs, crates/qrp-qql/tests/exit.rs) \
         and list it as COVERED, or list it in GAPS with the reason."
    );
    // worker.rs is covered by a test of its own (it runs the compute, which is not a path
    // that names an entry point itself).
    let stale: Vec<_> = listed
        .iter()
        .filter(|f| !found.contains(*f) && f.as_str() != "crates/qrp-cli/src/worker.rs")
        .collect();
    assert!(
        stale.is_empty(),
        "listed in crates/qrp-cli/tests/rule_paths.rs and no longer running rules (or gone): \
         {stale:?}. Take them off the list."
    );
}

#[test]
fn a_covered_file_names_a_test_that_exists() {
    let root = repository();
    let mut both = BTreeSet::new();
    for (file, tests, name) in COVERED {
        assert!(
            root.join(file).is_file(),
            "{file}: no such file (COVERED of rule_paths.rs)"
        );
        let text = std::fs::read_to_string(root.join(tests))
            .unwrap_or_else(|e| panic!("{tests}: cannot be read ({e})"));
        assert!(
            text.contains(&format!("fn {name}(")),
            "{tests} has no test `{name}` (COVERED of rule_paths.rs says it covers {file})"
        );
        assert!(
            !both.contains(&(file, name)),
            "{file} / {name} is listed twice"
        );
        both.insert((file, name));
    }
    let gaps: BTreeSet<_> = GAPS.iter().map(|(f, _)| *f).collect();
    for (file, _, _) in COVERED {
        assert!(
            !gaps.contains(file),
            "{file} is both COVERED and in GAPS of rule_paths.rs"
        );
    }
}
