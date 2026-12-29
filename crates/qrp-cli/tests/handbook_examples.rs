//! The examples of the handbook (docs/handbook/*.md) are real: every fenced block marked
//! `qrp-script` lowers and type-checks as a Strategy, and every function an inline `name(…)`
//! of the text names is a function of the language, a measure of QQL, or one of the script's
//! statements. A change to the language that breaks an example, or a rename that leaves the
//! text behind, fails here instead of reaching a reader. (This lives in qrp-cli because it
//! reads the vocabularies of the language, qrp-feature, and of QQL, qrp-qql.)

use std::fs;
use std::path::PathBuf;

use qrp_strategy::Strategy;

fn chapters() -> Vec<(String, String)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/handbook");
    let mut found: Vec<(String, String)> = fs::read_dir(&dir)
        .expect("docs/handbook")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read_to_string(&p).unwrap(),
            )
        })
        .collect();
    found.sort();
    found
}

/// The blocks that open with ```` ```qrp-script ````.
fn scripts(text: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut open: Option<Vec<&str>> = None;
    for line in text.lines() {
        match (&mut open, line.trim_end()) {
            (None, "```qrp-script") => open = Some(Vec::new()),
            (Some(lines), "```") => {
                blocks.push(lines.join("\n") + "\n");
                open = None;
            }
            (Some(lines), _) => lines.push(line),
            (None, _) => {}
        }
    }
    blocks
}

#[test]
fn every_script_example_checks() {
    let mut checked = 0;
    for (file, text) in chapters() {
        for (k, script) in scripts(&text).iter().enumerate() {
            let at = format!("{file} の {} 番目の qrp-script", k + 1);
            let lowered = qrp_strategy::script::lower(script)
                .unwrap_or_else(|e| panic!("{at}: {e:?}\n{script}"));
            let definition = lowered.definition();
            let expanded = definition
                .expand(&qrp_dsl::expand::NoFeatures)
                .unwrap_or_else(|e| panic!("{at}: {e:?}\n{script}"));
            let result = Strategy::check(&expanded.definition, &[]);
            assert!(
                result.diagnostics.is_empty(),
                "{at}: {:?}\n{script}",
                result.diagnostics
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "no qrp-script example was found");
}

/// The words a script writes like a call but that are statements, not functions.
const STATEMENTS: [&str; 10] = [
    "entry",
    "exit",
    "exit_held",
    "exit1",
    "exit2",
    "exit3",
    "exit4",
    "select",
    "universe",
    "chart",
];

#[test]
fn the_functions_the_text_names_exist() {
    let known: std::collections::BTreeSet<&str> = qrp_feature::help()
        .functions
        .iter()
        .map(|f| f.name)
        .chain(qrp_qql::MEASURE_FUNCTIONS)
        .collect();
    let mut problems = Vec::new();
    for (file, text) in chapters() {
        // The inline code spans: between single backticks, outside the fenced blocks.
        let mut fenced = false;
        for line in text.lines() {
            if line.trim_start().starts_with("```") {
                fenced = !fenced;
                continue;
            }
            if fenced {
                continue;
            }
            for (i, span) in line.split('`').enumerate() {
                if i % 2 == 0 {
                    continue;
                }
                let name: String = span
                    .chars()
                    .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_')
                    .collect();
                if name.is_empty() || !span[name.len()..].starts_with('(') {
                    continue;
                }
                if !known.contains(name.as_str())
                    && !STATEMENTS.contains(&name.as_str())
                    && !qrp_strategy::script::UNIVERSE_TERMS.contains(&name.as_str())
                    // A rate written by the currencies' roles in the rules of an FX trial
                    // (written out as a pair's close before the rules are compiled).
                    && name != qrp_qql::fx_rate::NAME
                    // The statements of an FX script (`market(fx, …)`, `stop_loss(…)`, …).
                    && !qrp_strategy::fx_script::STATEMENTS.contains(&name.as_str())
                    // The functions of the expressions over FX bars alone (not offered where a
                    // Feature is written).
                    && !qrp_dsl::Function::from_name(&name).is_some_and(|f| f.is_of_bars())
                    // A `carry` row read some bars before (`prev(name, k)`): a word of the
                    // rows, not a function.
                    && name != "prev"
                    // The functions only a `chart(…)` takes (the language has none of them).
                    && !qrp_strategy::script::HindsightKind::ALL
                        .iter()
                        .any(|k| k.name() == name)
                {
                    problems.push(format!("{file}: `{span}`"));
                }
            }
        }
    }
    assert!(
        problems.is_empty(),
        "not a function of the language or a measure of QQL: {problems:?}"
    );
}
