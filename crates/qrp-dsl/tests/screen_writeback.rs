//! The screen's write-back, read by the engine (engine bug classification B, 2026-12-24: 旧番号 1438・旧番号 1426・旧番号 1443・旧番号 1423).
//!
//! `frontend/src/writebackRoundtrip.test.ts` writes values chosen on the screen into scripts, over the combinations of the
//! declaration's kind, how it was written and the size and sign of the value, and keeps each script with what the screen wrote
//! and said in `frontend/src/fixtures/writeback-roundtrip.json` (that test fails when the fixture is not what the screen writes
//! now). Here the engine compiles each script (as a Feature: the `$名前: 値` line is read the same way in a Strategy): it must take it, give the name the kind it had, and hold the value the screen
//! wrote and said.

use qrp_dsl::{Mode, ParamValue, Program};
use serde_json::Value;

#[test]
fn the_engine_reads_what_the_screen_wrote_back_as_the_same_kind_and_value() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../frontend/src/fixtures/writeback-roundtrip.json"
    );
    let cases: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(cases.len() >= 100, "{} cases", cases.len());
    for case in &cases {
        let script = case["script"].as_str().unwrap();
        let name = case["name"].as_str().unwrap();
        let written = case["written"].as_str().unwrap();
        let program = Program::compile(script, Mode::Feature, &[])
            .unwrap_or_else(|d| panic!("{case}: the engine refused it: {d:?}"));
        let declared = program
            .parameters()
            .iter()
            .find(|p| p.name == name)
            .unwrap_or_else(|| panic!("{case}: no ${name}"));
        match (case["kind"].as_str().unwrap(), declared.default) {
            ("Int", ParamValue::Int(v)) => assert_eq!(v.to_string(), written, "{case}"),
            ("Number", ParamValue::Number(v)) => {
                assert_eq!(
                    v,
                    written.parse::<f64>().unwrap(),
                    "{case}: the screen said {written}"
                )
            }
            (kind, got) => panic!("{case}: was {kind}, the engine reads {got:?}"),
        }
    }
}
