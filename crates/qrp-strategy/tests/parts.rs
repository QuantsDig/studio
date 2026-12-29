//! A Strategy script that `use`s a saved part is the script with the part's variables copied in
//! by hand (docs/spec/strategy.md 部品).

mod common;

use common::*;
use qrp_feature::Library;
use qrp_feature::parts::{NewPart, PartStore};
use qrp_strategy::Strategy;
use qrp_strategy::script::lower;

const BREAKOUT: &str = "\
$N: 5
input primary s: equity_bar
@comment \"the highest close of the last N days\"
high = rolling_max(s.adj_close, $N)
breakout = s.adj_close >= high
export breakout, high
";

const STOPS: &str = "\
$Drop: 0.9
input primary s: equity_bar
stop = s.close < position.entry_price * $Drop
export stop
";

fn save(root: &std::path::Path, name: &str, source: &str) -> qrp_feature::parts::PartVersion {
    PartStore::new(root)
        .save(
            None,
            &NewPart {
                name,
                description: "",
                source,
                saved_at: "2026-11-20T00:00:00Z",
            },
        )
        .unwrap_or_else(|e| panic!("{e}"))
}

fn expanded(script: &str, library: &Library) -> qrp_strategy::Definition {
    let lowered = lower(script).unwrap_or_else(|e| panic!("{e:?}"));
    let definition = lowered.definition();
    definition
        .expand(library)
        .unwrap_or_else(|e| panic!("{e:?}"))
        .definition
}

#[test]
fn a_used_part_runs_as_the_variables_copied_by_hand() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "breakout", BREAKOUT);
    save(root.path(), "stops", STOPS);
    let library = Library::load(root.path()).unwrap();

    let used = "\
$w: 3
import primary jquants.equity.daily as s
use breakout(s, N=$w) as bo
use stops(s) as st
entry(bo.breakout)
exit_held(st.stop)
";
    let by_hand = "\
$w: 3
import primary jquants.equity.daily as s
high = rolling_max(s.adj_close, $w)
breakout = s.adj_close >= high
stop = s.close < position.entry_price * 0.9
entry(breakout)
exit_held(stop)
";
    let used_lowered = lower(used).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(used_lowered.part_uses.len(), 2);
    assert_eq!(used_lowered.part_uses[0].name, "breakout");
    assert_eq!(used_lowered.part_uses[0].prefix, "bo");
    assert_eq!(used_lowered.part_uses[0].version, None);

    let from_parts = expanded(used, &library);
    let from_hand = expanded(by_hand, &library);
    // Both compile and run to the same trades.
    Strategy::compile(&from_parts, &[]).unwrap_or_else(|e| panic!("{e:?}"));

    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..w.sessions.len() {
        let close = 10.0 + (k as f64 * 0.7).sin() * 3.0 + k as f64 * 0.2;
        w.bar(A, k, close, close);
        w.bar(B, k, 20.0 - k as f64 * 0.3, 20.0 - k as f64 * 0.3);
    }
    for code in [A, B] {
        w.classify_in(code, "0111");
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let request = request(s[3], s[s.len() - 1], "10000000");
    let w3 = [("w", qrp_dsl::ParamValue::Int(3))];
    let a = run_with(&view, &from_parts, &w3, &request);
    let b = run_with(&view, &from_hand, &w3, &request);
    let fills = |r: &Run| {
        r.read()
            .fills()
            .unwrap()
            .into_iter()
            .map(|f| (f.instrument_id, f.fill_time, f.quantity))
            .collect::<Vec<_>>()
    };
    assert!(!fills(&a).is_empty(), "the test should trade");
    assert_eq!(fills(&a), fills(&b));
    assert_eq!(
        serde_json::to_string(&a.summary).unwrap(),
        serde_json::to_string(&b.summary).unwrap()
    );
}

#[test]
fn a_version_is_pinned_with_at_and_omitted_means_the_latest_not_hidden() {
    let root = tempfile::tempdir().unwrap();
    let v1 = save(root.path(), "breakout", BREAKOUT);
    let store = PartStore::new(root.path());
    let v2 = store
        .save(
            Some(&v1.part_id),
            &NewPart {
                name: "breakout",
                description: "",
                source: &BREAKOUT.replace("$N: 5", "$N: 7"),
                saved_at: "2026-11-21T00:00:00Z",
            },
        )
        .unwrap();
    assert_eq!(v2.version, 2);
    let library = Library::load(root.path()).unwrap();
    let script = |at: &str| {
        format!(
            "$w: 3\nimport primary jquants.equity.daily as s\nuse breakout{at}(s, N=$w) as bo\nentry(bo.breakout)\nexit(s.volume < 0)\n"
        )
    };
    let text = |at: &str| expanded(&script(at), &library).entry;
    assert_eq!(text(""), text("@2"));
    // The two versions differ only in the default of `$N`, which the call sets: same text.
    assert_eq!(text("@1"), text("@2"));
    assert!(
        lower(&script("@2")).unwrap().part_uses[0].version == Some(2),
        "the pinned version is read"
    );
    // A version that does not exist is not found.
    let missing = lower(&script("@9")).unwrap().definition();
    assert!(missing.expand(&library).is_err());
    // Hidden: omitted skips it, a pin still reads it.
    store.hide(&v1.part_id, 2).unwrap();
    let library = Library::load(root.path()).unwrap();
    assert!(
        lower(&script(""))
            .unwrap()
            .definition()
            .expand(&library)
            .is_ok()
    );
    assert!(
        lower(&script("@2"))
            .unwrap()
            .definition()
            .expand(&library)
            .is_ok()
    );
}

#[test]
fn a_part_that_reads_the_position_is_only_valid_where_the_position_is_read() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "stops", STOPS);
    let library = Library::load(root.path()).unwrap();
    let script = |role: &str| {
        format!(
            "import primary jquants.equity.daily as s\nuse stops(s) as st\nentry(s.volume > 0)\n{role}(st.stop)\n"
        )
    };
    let held = expanded(&script("exit_held"), &library);
    Strategy::compile(&held, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    // In `exit` (the market's, not a position's) the expanded text reads `position`.
    let lowered = lower(&script("exit")).unwrap_or_else(|e| panic!("{e:?}"));
    let definition = lowered.definition();
    let outcome = definition
        .expand(&library)
        .map_err(|e| format!("{e:?}"))
        .and_then(|e| Strategy::compile(&e.definition, &[]).map_err(|e| format!("{e:?}")));
    let error = outcome.unwrap_err();
    assert!(error.contains("POSITION"), "{error}");
}

#[test]
fn the_script_refuses_what_it_cannot_lower() {
    let refused = |script: &str| lower(script).err().map(|e| e.code);
    let head = "import primary jquants.equity.daily as s\n";
    // The alias is used before its `use` line.
    assert_eq!(
        refused(&format!(
            "{head}entry(bo.breakout)\nuse breakout(s) as bo\n"
        )),
        Some("STRATEGY_SCRIPT_USE_BEFORE_DEFINITION")
    );
    // The alias is a variable's name too.
    assert_eq!(
        refused(&format!(
            "{head}use breakout(s) as bo\nbo = s.close > 1\nentry(bo)\n"
        )),
        Some("STRATEGY_SCRIPT_NAME_COLLISION")
    );
    // The alias is a reserved word.
    assert_eq!(
        refused(&format!("{head}use breakout(s) as s\nentry(s.close > 1)\n")),
        Some("STRATEGY_SCRIPT_NAME_COLLISION")
    );
}

const FLOOR: &str = "\
$N: 3
$Keep: 0.97
input primary s: equity_bar
@comment \"the lowest adjusted close of the N days before the buy\"
snapshot base = rolling_min(s.adj_close, $N)
below = s.adj_close < position.snap.base * $Keep
export below
";

/// A part that declares a snapshot: the Strategy that uses it is the Strategy that declares the
/// snapshot and reads it by hand, and the snapshot is declared once per effective expression.
#[test]
fn a_part_that_declares_a_snapshot_runs_as_the_snapshot_declared_by_hand() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "floor", FLOOR);
    let library = Library::load(root.path()).unwrap();

    let used = "\
$w: 3
import primary jquants.equity.daily as s
use floor(s, N=$w) as fl
entry(s.adj_close > lag(s.adj_close, 1))
exit_held(fl.below)
";
    let by_hand = "\
$w: 3
import primary jquants.equity.daily as s
snapshot base = rolling_min(s.adj_close, $w)
entry(s.adj_close > lag(s.adj_close, 1))
exit_held(s.adj_close < position.snap.base * 0.97)
";
    let from_parts = expanded(used, &library);
    let from_hand = expanded(by_hand, &library);
    // The snapshot is declared in the Strategy, named by the part, the snapshot and what it came to.
    let declared: Vec<&str> = from_parts
        .declarations
        .lines()
        .filter(|l| l.starts_with("snapshot "))
        .collect();
    assert_eq!(declared.len(), 1, "{}", from_parts.declarations);
    assert!(
        declared[0].starts_with("snapshot floor__base_"),
        "{}",
        declared[0]
    );
    assert!(
        declared[0].contains("rolling_min(s.adj_close, $w)"),
        "{}",
        declared[0]
    );
    assert!(
        from_parts
            .exit_held
            .as_deref()
            .is_some_and(|e| e.contains("position.snap.floor__base_")),
        "{:?}",
        from_parts.exit_held
    );
    Strategy::compile(&from_parts, &[]).unwrap_or_else(|e| panic!("{e:?}"));

    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..w.sessions.len() {
        // Rises for eight sessions, then falls below the lows the buys were taken from.
        let close = if k < 8 { 10.0 + k as f64 * 0.5 } else { 6.0 };
        w.bar(A, k, close, close);
        w.bar(B, k, 20.0 - k as f64 * 0.3, 20.0 - k as f64 * 0.3);
    }
    for code in [A, B] {
        w.classify_in(code, "0111");
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let request = request(s[4], s[s.len() - 1], "10000000");
    let w3 = [("w", qrp_dsl::ParamValue::Int(3))];
    let a = run_with(&view, &from_parts, &w3, &request);
    let b = run_with(&view, &from_hand, &w3, &request);
    let fills = |r: &Run| {
        r.read()
            .fills()
            .unwrap()
            .into_iter()
            .map(|f| (f.instrument_id, f.fill_time, f.quantity))
            .collect::<Vec<_>>()
    };
    assert!(fills(&a).iter().any(|f| f.2 > 0), "the test should buy");
    assert!(
        fills(&a).iter().any(|f| f.2 < 0),
        "the test should sell by the snapshot"
    );
    assert_eq!(fills(&a), fills(&b));

    // Two uses with the same arguments share the snapshot; with other arguments, each has its own.
    let twice = "\
$w: 3
import primary jquants.equity.daily as s
use floor(s, N=$w) as f1
use floor(s, N=$w, Keep=0.9) as f2
use floor(s, N=5) as f3
entry(s.adj_close > lag(s.adj_close, 1))
exit_held(f1.below | f2.below | f3.below)
";
    let both = expanded(twice, &library);
    let names: Vec<&str> = both
        .declarations
        .lines()
        .filter(|l| l.starts_with("snapshot "))
        .map(|l| l.split_whitespace().nth(1).unwrap())
        .collect();
    assert_eq!(names.len(), 2, "{}", both.declarations);
    assert_ne!(names[0], names[1]);
    Strategy::compile(&both, &[]).unwrap_or_else(|e| panic!("{e:?}"));
}
