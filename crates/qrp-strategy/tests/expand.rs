//! A Strategy that calls saved Features is the Strategy written by hand (docs/spec/dsl.md §9).

mod common;

use common::*;
use qrp_dsl::expand::{FeatureLookup, FeatureSource, Lookup};
use qrp_strategy::{Role, Strategy};

struct Features(Vec<FeatureSource>);

impl FeatureLookup for Features {
    fn find(&self, name: &str, version: Option<u32>) -> Lookup {
        self.0
            .iter()
            .filter(|f| f.name == name && version.is_none_or(|v| f.version == v))
            .max_by_key(|f| f.version)
            .map_or(Lookup::NotFound, |f| Lookup::Found(f.clone()))
    }
}

fn features() -> Features {
    let feature = |id: &str, name: &str, source: &str| FeatureSource {
        feature_id: id.into(),
        version: 1,
        name: name.into(),
        source: source.into(),
        snapshots: Vec::new(),
    };
    Features(vec![
        feature(
            "f1",
            "volume_gate",
            "$Max:5000\ninput primary s: equity_bar\ndigital_score(s.volume, 0, $Max)",
        ),
        feature(
            "f3",
            "stop97",
            "input primary s: equity_bar\ns.close * 0.97",
        ),
        feature(
            "f4",
            "up_day",
            "input primary s: equity_bar\ns.close > s.open",
        ),
        feature(
            "f5",
            "wrapped_stop",
            "input primary s: equity_bar\nrolling_min(s.low, 3)\n  * 0.97\n  + 0.0",
        ),
        feature(
            "f6",
            "wrapped_up",
            "input primary s: equity_bar\ns.close\n  > s.open",
        ),
        feature(
            "f7",
            "wrapped_shares",
            "input primary s: equity_bar\ns.volume\n  * 1.0",
        ),
        feature(
            "f8",
            "broken",
            "input primary s: equity_bar\ns.nofield\n  * 2",
        ),
        feature(
            "f2",
            "loud",
            "$Min:5000\ninput primary s: equity_bar\ns.volume > $Min",
        ),
    ])
}

fn world() -> World {
    let mut w = World::new("2024-06-03", "2024-06-28");
    w.bar(A, 0, 3.0, 3.0);
    w.bar(A, 1, 3.1, 0.5);
    w.row(A, 2, 0.5, 0.6, Some(9000.0), Some(1.0));
    w.bar(A, 3, 2.0, 2.0);
    w.classify(A);
    w
}

#[test]
fn calls_run_as_the_hand_written_strategy_does() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let by_hand = definition("digital_score(s.volume, 0, 5000)", "s.volume > 5000", 0.5);
    let called = definition("volume_gate(s)", "loud(s, Min=5000)", 0.5);
    let expansion = called.expand(&features()).unwrap();
    assert!(expansion.is_expanded());

    let hand = Strategy::compile(&by_hand, &[]).unwrap();
    let expanded = Strategy::compile(&expansion.definition, &[]).unwrap();
    assert_eq!(hand.entry.canonical(), expanded.entry.canonical());
    assert_eq!(hand.entry.digest(), expanded.entry.digest());
    assert_eq!(hand.exit.canonical(), expanded.exit.canonical());

    let request = request(s[0], s[3], "1000");
    let one = run(&view, &by_hand, &request);
    let two = run(&view, &expansion.definition, &request);
    let fills = |r: &Run| {
        r.read()
            .fills()
            .unwrap()
            .into_iter()
            .map(|f| (f.fill_time, f.quantity, f.price))
            .collect::<Vec<_>>()
    };
    assert_eq!(fills(&one), fills(&two));
    assert_eq!(
        one.summary.result.final_equity,
        two.summary.result.final_equity
    );
    assert_eq!(one.summary.result.final_cash, two.summary.result.final_cash);

    // The calls, by role, in the text as written.
    let calls = expansion.calls();
    assert_eq!(
        calls
            .iter()
            .map(|(role, call)| (*role, call.name.as_str(), call.version))
            .collect::<Vec<_>>(),
        vec![(Role::Entry, "volume_gate", 1), (Role::Exit, "loud", 1)]
    );
    assert_eq!((calls[0].1.span.start, calls[0].1.span.end), (0, 14));
}

#[test]
fn a_diagnostic_inside_a_call_is_located_at_the_call() {
    let called = definition("volume_gate(s, Max=-1)", "loud(s)", 0.5);
    let expansion = called.expand(&features()).unwrap();
    let checked = Strategy::check(&expansion.definition, &[]);
    assert!(!checked.diagnostics.is_empty());
    for found in checked.diagnostics {
        let located = expansion.locate(found);
        assert_eq!(located.role, Some(Role::Entry));
        let span = located.diagnostic.span;
        assert_eq!((span.start, span.end), (0, 22), "{located:?}");
        assert!(
            located
                .diagnostic
                .message
                .starts_with("`volume_gate@1` の中:"),
            "{located:?}"
        );
    }
}

#[test]
fn a_call_that_cannot_be_expanded_is_a_diagnostic_of_its_role() {
    let called = definition("volume_gate(s)", "loud@7(s)", 0.5);
    let found = called.expand(&features()).err().unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].role, Some(Role::Exit));
    assert_eq!(found[0].diagnostic.code, "DSL_FEATURE_NOT_FOUND");
    assert_eq!(
        (found[0].diagnostic.span.start, found[0].diagnostic.span.end),
        (0, 9)
    );
}

fn with_declarations(declarations: &str, exit: &str) -> qrp_strategy::Definition {
    let mut d = definition("digital_score(s.volume, 0, 5000)", exit, 0.5);
    d.declarations = format!("{IMPORT}\n{declarations}");
    // The terms that read the position are the held-only column.
    qrp_strategy::script::split_held(&d)
}

#[test]
fn calls_in_snapshot_and_track_lines_are_the_lines_written_by_hand() {
    let exit = "s.close < position.snap.stop | s.close < position.track.low";
    let by_hand = with_declarations(
        "snapshot stop = s.close * 0.97\ntrack low = min(s.close * 0.97) when s.close > s.open",
        exit,
    );
    let called = with_declarations(
        "snapshot stop = stop97(s)\ntrack low = min(stop97(s)) when up_day(s)",
        exit,
    );
    let expansion = called.expand(&features()).unwrap();
    assert!(expansion.is_expanded());
    let hand = Strategy::check(&by_hand, &[]);
    let expanded = Strategy::check(&expansion.definition, &[]);
    assert!(hand.diagnostics.is_empty(), "{:?}", hand.diagnostics);
    assert!(
        expanded.diagnostics.is_empty(),
        "{:?}",
        expanded.diagnostics
    );
    assert_eq!(hand.snapshots.len(), 1);
    assert_eq!(hand.tracks.len(), 1);
    assert_eq!(
        hand.snapshots[0].program.canonical(),
        expanded.snapshots[0].program.canonical()
    );
    assert_eq!(
        hand.snapshots[0].program.digest(),
        expanded.snapshots[0].program.digest()
    );
    let markets = |c: &qrp_strategy::Checked| {
        c.tracks[0]
            .markets()
            .map(|p| p.canonical().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(markets(&hand), markets(&expanded));
    assert!(!expanded.tracks[0].markets().next().is_none());
}

#[test]
fn a_call_that_cannot_be_expanded_in_a_snapshot_line_is_a_diagnostic_of_the_declarations() {
    let called = with_declarations("snapshot stop = nope@7(s)", "s.close < position.snap.stop");
    let found = called.expand(&features()).err().unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].role, None);
    assert_eq!(found[0].diagnostic.code, "DSL_FEATURE_NOT_FOUND");
    let chars: Vec<char> = called.declarations.chars().collect();
    let span = found[0].diagnostic.span;
    assert_eq!(
        chars[span.start..span.end].iter().collect::<String>(),
        "nope@7(s)"
    );

    let called = with_declarations("track low = min(nope@7(s))", "s.close < position.track.low");
    let found = called.expand(&features()).err().unwrap();
    assert_eq!(found[0].diagnostic.code, "DSL_FEATURE_NOT_FOUND");
    let chars: Vec<char> = called.declarations.chars().collect();
    let span = found[0].diagnostic.span;
    assert_eq!(
        chars[span.start..span.end].iter().collect::<String>(),
        "nope@7(s)"
    );
}

#[test]
fn a_diagnostic_after_an_expanded_line_is_placed_in_the_text_as_written() {
    // The first line grows when expanded; the type error of the second is still where it is
    // written.
    let called = with_declarations(
        "snapshot stop = stop97(s)\nsnapshot size = s.volume",
        "s.close < position.snap.stop | s.close < position.snap.size",
    );
    let expansion = called.expand(&features()).unwrap();
    let checked = Strategy::check(&expansion.definition, &[]);
    assert!(!checked.diagnostics.is_empty());
    let chars: Vec<char> = called.declarations.chars().collect();
    let located: Vec<_> = checked
        .diagnostics
        .into_iter()
        .map(|d| expansion.locate(d))
        .filter(|d| d.role.is_none())
        .collect();
    assert!(!located.is_empty());
    for found in located {
        let span = found.diagnostic.span;
        let text: String = chars[span.start..span.end].iter().collect();
        assert!(text.contains("s.volume"), "{text:?} {found:?}");
    }
}

#[test]
fn a_feature_written_over_several_lines_stays_one_declaration() {
    let exit = "s.close < position.snap.stop | s.close < position.track.low";
    let by_hand = with_declarations(
        "snapshot stop = (rolling_min(s.low, 3) * 0.97 + 0.0)\ntrack low = min((rolling_min(s.low, 3) * 0.97 + 0.0)) when (s.close > s.open)",
        exit,
    );
    let called = with_declarations(
        "snapshot stop = wrapped_stop(s)\ntrack low = min(wrapped_stop(s)) when wrapped_up(s)",
        exit,
    );
    let expansion = called.expand(&features()).unwrap();
    assert!(
        !expansion
            .definition
            .declarations
            .trim()
            .lines()
            .skip(1)
            .any(|l| {
                !(l.trim_start().starts_with("snapshot") || l.trim_start().starts_with("track"))
            }),
        "{}",
        expansion.definition.declarations
    );
    let hand = Strategy::check(&by_hand, &[]);
    let expanded = Strategy::check(&expansion.definition, &[]);
    assert!(hand.diagnostics.is_empty(), "{:?}", hand.diagnostics);
    assert!(
        expanded.diagnostics.is_empty(),
        "{:?}",
        expanded.diagnostics
    );
    assert_eq!(hand.snapshots.len(), 1);
    assert_eq!(expanded.tracks.len(), 1);
    assert_eq!(
        hand.snapshots[0].program.canonical(),
        expanded.snapshots[0].program.canonical()
    );
}

#[test]
fn a_diagnostic_inside_a_call_of_a_snapshot_or_track_line_is_said_by_the_call() {
    let called = with_declarations(
        "snapshot stop = broken(s)\ntrack size = max(broken(s))",
        "s.close < position.snap.stop | s.close < position.track.size",
    );
    let expansion = called.expand(&features()).unwrap();
    let checked = Strategy::check(&expansion.definition, &[]);
    let chars: Vec<char> = called.declarations.chars().collect();
    let located: Vec<_> = checked
        .diagnostics
        .into_iter()
        .map(|d| expansion.locate(d))
        .filter(|d| d.role.is_none())
        .collect();
    // One for each line.
    assert_eq!(located.len(), 2, "{located:?}");
    for found in located {
        let span = found.diagnostic.span;
        let text: String = chars[span.start..span.end].iter().collect();
        assert_eq!(text, "broken(s)", "{found:?}");
        assert!(
            found.diagnostic.message.starts_with("`broken@1` の中:"),
            "{found:?}"
        );
    }
}
