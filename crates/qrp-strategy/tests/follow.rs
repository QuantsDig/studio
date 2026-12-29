//! The check a version passes before an operation that follows its Strategy switches to it
//! (`follow::check_version`): it runs, binds the operation's parameters, and has the structure
//! of the version in force.

mod common;

use common::*;
use qrp_dsl::ParamValue;
use qrp_strategy::StrategyStore;
use qrp_strategy::follow::{Switch, check_version, plan_switch};
use qrp_strategy::script::lift;

fn save(store: &StrategyStore, id: Option<&str>, d: &qrp_strategy::Definition) -> (String, u32) {
    let saved = store
        .save(id, "x", &lift(d), "2024-06-01T00:00:00Z")
        .unwrap();
    (saved.strategy_id, saved.version)
}

#[test]
fn a_version_of_the_same_structure_passes_and_others_say_why_not() {
    let root = tempfile::tempdir().unwrap();
    let store = StrategyStore::new(root.path());
    let library = qrp_feature::Library::load(root.path()).unwrap();
    let with_w = |entry: &str, exit: &str| {
        let mut d = definition(entry, exit, 0.5);
        d.declarations = format!("$w:3\n{}", d.declarations);
        d
    };
    let base = with_w(
        "digital_score(rolling_mean(s.volume, $w), 0, 5000)",
        "s.volume > 5000",
    );
    let (id, v1) = save(&store, None, &base);
    let w = [("w".to_owned(), ParamValue::Int(3))];
    // Another Entry and Exit, the same structure.
    let edited = with_w(
        "digital_score(rolling_mean(s.volume, $w), 0, 4000)",
        "s.volume > 6000",
    );
    let (_, v2) = save(&store, Some(&id), &edited);
    let check = |wanted: u32, values: &[(String, ParamValue)]| {
        check_version(&store, &library, &id, v1, wanted, values)
    };
    assert_eq!(check(v2, &w), Ok(vec![]));
    assert_eq!(check(v1, &w), Ok(vec![]));

    // A held-only Exit changes the columns.
    let mut held = edited.clone();
    held.exit_held = Some("position.bars_held >= 2".into());
    let (_, v3) = save(&store, Some(&id), &held);
    let error = check(v3, &w).unwrap_err();
    assert_eq!(error.code, "STRATEGY_VERSION_STRUCTURE_DIFFERS");
    // The screen shows the message: it names no version number.
    assert!(
        error.message.contains("いま動いている内容と構造が違う"),
        "{}",
        error.message
    );
    assert!(!error.message.contains("版は第"), "{}", error.message);

    // A declared parameter the operation does not hold is given its declared default, which
    // the check hands back to be written down.
    let mut declared = edited.clone();
    declared.declarations = format!("$z:1\n{}", declared.declarations);
    declared.entry = "digital_score(rolling_mean(s.volume, $w) * $z, 0, 5000)".into();
    let (_, v4) = save(&store, Some(&id), &declared);
    assert_eq!(
        check(v4, &w),
        Ok(vec![("z".to_owned(), ParamValue::Int(1))])
    );

    // A parameter the version in force uses and the new one no longer declares would lose its
    // value without a word: the operation does not switch by itself, and the plan of the
    // switch says what is dropped. A renamed parameter is one dropped and one given its default.
    let dropped = definition("digital_score(s.volume, 0, 4000)", "s.volume > 6000", 0.5);
    let (_, v5) = save(&store, Some(&id), &dropped);
    let error = check(v5, &w).unwrap_err();
    assert_eq!(error.code, "OPERATION_PARAMETER_DROPPED");
    assert!(error.message.contains("$w"), "{}", error.message);
    assert_eq!(
        plan_switch(&store, &library, &id, v1, v5, &w),
        Ok(Switch {
            carried: vec![],
            dropped: w.to_vec(),
            filled: vec![],
        })
    );
    let mut renamed = edited.clone();
    renamed.declarations = renamed.declarations.replace("$w:3", "$width:7");
    renamed.entry = renamed.entry.replace("$w", "$width");
    let (_, v6) = save(&store, Some(&id), &renamed);
    assert_eq!(
        check(v6, &w).unwrap_err().code,
        "OPERATION_PARAMETER_DROPPED"
    );
    assert_eq!(
        plan_switch(&store, &library, &id, v1, v6, &w),
        Ok(Switch {
            carried: vec![],
            dropped: w.to_vec(),
            filled: vec![("width".to_owned(), ParamValue::Int(7))],
        })
    );
    // A value the version in force already ignores is not dropped by the switch.
    let stale = [w[0].clone(), ("old".to_owned(), ParamValue::Int(1))];
    assert_eq!(check(v2, &stale), Ok(vec![]));

    // A value of another type than the declared one is not bound.
    let wrong = [("w".to_owned(), ParamValue::Bool(true))];
    assert!(check(v2, &wrong).is_err());

    // A version that is not there.
    assert_eq!(check(99, &w).unwrap_err().code, "STRATEGY_NOT_FOUND");
}
