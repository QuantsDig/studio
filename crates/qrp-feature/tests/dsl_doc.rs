//! The function table of docs/spec/dsl.md §5 and the editor's Help (`help()`) name the same
//! functions. The sentences are two texts and are not compared; only a function that one has
//! and the other lacks is found here.

use std::collections::BTreeSet;

const DSL: &str = include_str!("../../../docs/spec/dsl.md");

/// The names in the first column of the table of `## 5. 関数`: each code span's leading
/// identifier (`rolling_mean(x, w)` → `rolling_mean`).
fn documented() -> BTreeSet<String> {
    let section = DSL
        .split("\n## 5. 関数")
        .nth(1)
        .expect("dsl.md has the section 5")
        .split("\n## 6.")
        .next()
        .unwrap();
    let mut names = BTreeSet::new();
    for line in section.lines().filter(|l| l.starts_with("| `")) {
        let cell = line.trim_start_matches('|').split('|').next().unwrap();
        for (i, span) in cell.split('`').enumerate() {
            if i % 2 == 1 {
                let name: String = span
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    names.insert(name);
                }
            }
        }
    }
    names
}

#[test]
fn dsl_md_and_the_help_name_the_same_functions() {
    let in_doc = documented();
    assert!(in_doc.len() >= 51, "the table was not read: {in_doc:?}");
    let in_help: BTreeSet<String> = qrp_feature::help()
        .functions
        .iter()
        .map(|f| f.name.to_owned())
        .collect();
    let only_doc: Vec<_> = in_doc.difference(&in_help).collect();
    let only_help: Vec<_> = in_help.difference(&in_doc).collect();
    assert!(
        only_doc.is_empty() && only_help.is_empty(),
        "only in dsl.md §5: {only_doc:?}; only in the Help: {only_help:?}"
    );
}
