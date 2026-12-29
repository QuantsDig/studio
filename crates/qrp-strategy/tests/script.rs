//! The Strategy script lowers to the definition a person would have written by hand
//! (strategy.md §2.2).

use qrp_dsl::Span;
use qrp_strategy::script::{Call, add_condition, drop_condition, lower, set_variable};
use qrp_strategy::{Role, Strategy, Threshold};

const SCRIPT: &str = "\
# a test Strategy
$w: 5
import primary jquants.equity.daily as s
snapshot tp = rolling_min(s.adj_low, 5)   # the low of the last five days

liquid = s.volume > 0  # traded
near_high = s.adj_close / rolling_max(s.adj_close, $w) >= 0.9
trigger = liquid & near_high | s.close > 1000
rank_by = rank(s.adj_close / rolling_max(s.adj_close, 20))

stop = s.adj_close < position.snap.tp
losing = position.bars_held >= 1 & s.close < position.entry_price

entry(liquid, near_high,
      score = rank_by, threshold = 0.5)   # all of them
exit_held(stop, losing)
";

#[test]
fn a_script_lowers_to_the_roles_of_a_definition() {
    let lowered = lower(SCRIPT).unwrap();
    assert_eq!(
        lowered.declarations,
        "$w: 5\nimport primary jquants.equity.daily as s\nsnapshot tp = rolling_min(s.adj_low, 5)"
    );
    assert_eq!(
        lowered.filter.as_deref(),
        Some("s.volume > 0 & s.adj_close / rolling_max(s.adj_close, $w) >= 0.9")
    );
    assert_eq!(
        lowered.entry,
        "rank(s.adj_close / rolling_max(s.adj_close, 20))"
    );
    assert_eq!(lowered.entry_threshold, Threshold::Value(0.5));
    assert_eq!(lowered.exit, "");
    assert_eq!(
        lowered.exit_held.as_deref(),
        Some(
            "s.adj_close < position.snap.tp | position.bars_held >= 1 & s.close < position.entry_price"
        )
    );
    assert!(lowered.selection.is_none() && lowered.exit1.is_none());
    // The definition compiles; the unused variable is told, not refused.
    let definition = lowered.definition();
    Strategy::compile(&definition, &[]).unwrap();
    assert_eq!(
        lowered
            .unused()
            .map(|v| v.name.as_str())
            .collect::<Vec<_>>(),
        vec!["trigger"]
    );
    // Which variables read the position.
    let reads: Vec<_> = lowered
        .variables
        .iter()
        .filter(|v| v.reads_position)
        .map(|v| v.name.as_str())
        .collect();
    assert_eq!(reads, vec!["stop", "losing"]);
    // The arguments, with the name of a bare variable.
    let names: Vec<_> = lowered
        .arguments
        .iter()
        .map(|a| (a.call.name(), a.index, a.name.clone()))
        .collect();
    assert_eq!(
        names,
        vec![
            ("entry", 0, Some("liquid".to_owned())),
            ("entry", 1, Some("near_high".to_owned())),
            ("exit_held", 0, Some("stop".to_owned())),
            ("exit_held", 1, Some("losing".to_owned())),
        ]
    );
}

#[test]
fn a_comment_changes_nothing_but_the_annotations() {
    let plain: String = SCRIPT
        .lines()
        .map(|line| match line.find('#') {
            Some(at) => line[..at].trim_end().to_owned(),
            None => line.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    let with = lower(SCRIPT).unwrap();
    let without = lower(&plain).unwrap();
    assert_eq!(with.definition(), without.definition());
    assert_eq!(with.annotations.len(), 4);
    assert!(without.annotations.is_empty());
    assert!(
        with.annotations
            .iter()
            .any(|a| a.trailing && a.text == "traded")
    );
    assert!(
        with.annotations
            .iter()
            .any(|a| !a.trailing && a.text == "a test Strategy")
    );
}

#[test]
fn a_variable_in_a_larger_expression_is_put_in_parentheses() {
    let script = "\
import primary jquants.equity.daily as s
up = s.close > s.open | s.close > 1000
entry(up & s.volume > 0)
exit(s.close < 1)
";
    let lowered = lower(script).unwrap();
    assert_eq!(
        lowered.filter.as_deref(),
        Some("(s.close > s.open | s.close > 1000) & s.volume > 0")
    );
}

#[test]
fn the_optional_parts_are_lowered() {
    let script = "\
$th: Number = 0.4
import primary jquants.equity.daily as s
entry(score = s.adj_close / rolling_max(s.adj_close, 5), threshold = $th)
select(s.volume > 0)
exit(s.close < 1, signal = s.adj_close, threshold = 0.9)
exit1(s.close < 5, ratio = 0.3)
";
    let lowered = lower(script).unwrap();
    assert!(lowered.filter.is_none());
    assert_eq!(
        lowered.entry_threshold,
        Threshold::Parameter("th".to_owned())
    );
    assert_eq!(lowered.selection.as_deref(), Some("s.volume > 0"));
    assert_eq!(lowered.exit_signal.as_deref(), Some("s.adj_close"));
    assert_eq!(lowered.exit_threshold, Some(0.9));
    assert_eq!(lowered.exit1.as_deref(), Some("s.close < 5"));
    assert_eq!(lowered.exit1_ratio, Some(0.3));
}

#[test]
fn an_entry_without_a_score_omits_the_signal() {
    let script = "\
import primary jquants.equity.daily as s
entry(s.volume > 0)
exit(s.close < 1)
";
    let lowered = lower(script).unwrap();
    assert!(lowered.entry.is_empty());
    assert_eq!(
        lowered.entry_threshold,
        Threshold::Value(qrp_strategy::OMITTED_SIGNAL_THRESHOLD)
    );
}

fn refusal(script: &str) -> (&'static str, String) {
    let found = lower(script).unwrap_err();
    let text: Vec<char> = script.chars().collect();
    let shown: String = text[found.span.start..found.span.end].iter().collect();
    (found.code, shown)
}

#[test]
fn the_script_refuses_what_it_cannot_read() {
    let head = "import primary jquants.equity.daily as s\n";
    let tail = "\nentry()\nexit(s.close < 1)\n";
    let case = |body: &str| refusal(&format!("{head}{body}{tail}"));
    assert_eq!(
        case("rank = s.close"),
        ("STRATEGY_SCRIPT_NAME_COLLISION", "rank = s.close".into())
    );
    assert_eq!(
        case("s = s.close"),
        ("STRATEGY_SCRIPT_NAME_COLLISION", "s = s.close".into())
    );
    assert_eq!(
        case("exit = 1"),
        ("STRATEGY_SCRIPT_NAME_COLLISION", "exit = 1".into())
    );
    assert_eq!(
        case("a = 1\na = 2"),
        ("STRATEGY_SCRIPT_VARIABLE", "a = 2".into())
    );
    assert_eq!(
        case("b = a + 1\na = 2"),
        ("STRATEGY_SCRIPT_USE_BEFORE_DEFINITION", "a".into())
    );
    assert_eq!(
        case("what is this"),
        ("STRATEGY_SCRIPT_STATEMENT", "what is this".into())
    );
    assert_eq!(
        case("entry(s.close > 1)"),
        ("STRATEGY_SCRIPT_CALL", "entry()".into())
    );
    assert_eq!(
        case("a = s.close > 1\nentry(bad = 1)"),
        ("STRATEGY_SCRIPT_ARGUMENT", "bad = 1".into())
    );
    assert_eq!(
        case("p = position.bars_held > 1\nselect(p)"),
        ("DSL_POSITION_CONTEXT_ROLE", "p".into())
    );
    assert_eq!(
        refusal("import primary jquants.equity.daily as s\nexit(s.close < 1)\n").0,
        "STRATEGY_SCRIPT_ENTRY_REQUIRED"
    );
    assert_eq!(
        refusal("import primary jquants.equity.daily as s\nentry()\n").0,
        "STRATEGY_SCRIPT_EXIT_REQUIRED"
    );
    assert_eq!(
        refusal("entry(s.close\nexit()").0,
        "STRATEGY_SCRIPT_PARENTHESIS"
    );
    assert_eq!(
        refusal(
            "import primary jquants.equity.daily as s\nentry(score = s.close)\nexit(s.close < 1)"
        )
        .0,
        "STRATEGY_ENTRY_THRESHOLD_REFERENCE"
    );
}

#[test]
fn a_diagnostic_of_the_lowered_definition_is_put_back_to_the_script() {
    let script = "\
import primary jquants.equity.daily as s
big = s.close > nosuchfield(s.volume)
entry(big)
exit(s.close < 1)
";
    let lowered = lower(script).unwrap();
    let found = Strategy::compile(&lowered.definition(), &[]).unwrap_err();
    let first = &found[0];
    assert_eq!(first.role, Some(Role::Filter));
    let at = lowered
        .locate(first.role, first.diagnostic.span)
        .expect("a position in the script");
    let text: Vec<char> = script.chars().collect();
    let shown: String = text[at.start..at.end].iter().collect();
    assert!(
        shown.contains("nosuchfield"),
        "{shown:?} {:?}",
        first.diagnostic
    );
    // The variable's definition line is where it points, not the `entry(big)` line.
    assert!(at.start < script.find("entry(big)").unwrap());
    assert!(Span::new(0, 0).start == 0);
}

#[test]
fn lifting_a_definition_and_lowering_it_again_gives_the_same_roles() {
    use qrp_strategy::Definition;
    let base = Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        declarations: "$w: 5\nimport primary jquants.equity.daily as s\nsnapshot tp = s.close"
            .to_owned(),
        filter: Some("s.volume > 0 & s.close > 1".to_owned()),
        entry: "rank(s.adj_close)".to_owned(),
        selection: Some("s.close > 2".to_owned()),
        exit: "s.close < 1 | (s.close > 9 & s.volume > 0) | position.bars_held > 5".to_owned(),
        exit1: Some("s.close < 3 | s.close > 8".to_owned()),
        exit_signal: Some("rank(s.adj_close)".to_owned()),
        exit_threshold: Some(0.9),
        entry_threshold: Threshold::Parameter("th".to_owned()),
        exit1_ratio: Some(0.3),
        exit_more_ratios: Vec::new(),
    };
    let lowered = lower(&qrp_strategy::script::lift(&base)).unwrap();
    let back = lowered.definition();
    assert_eq!(back.declarations, base.declarations);
    assert_eq!(back.filter.as_deref(), Some("s.volume > 0 & s.close > 1"));
    assert_eq!(back.entry, "rank(s.adj_close)");
    assert_eq!(back.selection, base.selection);
    // The terms that read the position are the held-only column; the others stay the Exit.
    assert_eq!(back.exit, "s.close < 1 | (s.close > 9 & s.volume > 0)");
    assert_eq!(back.exit_held.as_deref(), Some("position.bars_held > 5"));
    assert_eq!(back.exit1.as_deref(), Some("s.close < 3 | s.close > 8"));
    assert_eq!(back.exit_signal, base.exit_signal);
    assert_eq!(back.exit_threshold, base.exit_threshold);
    assert_eq!(back.entry_threshold, base.entry_threshold);
    assert_eq!(back.exit1_ratio, base.exit1_ratio);
    // A Filter with a top-level `|` stays one argument.
    let mut with_or = base.clone();
    with_or.filter = Some("s.volume > 0 | s.close > 1".to_owned());
    let lowered = lower(&qrp_strategy::script::lift(&with_or)).unwrap();
    assert_eq!(
        lowered.filter.as_deref(),
        Some("s.volume > 0 | s.close > 1")
    );
    assert_eq!(
        lowered
            .arguments
            .iter()
            .filter(|a| a.call.name() == "entry")
            .count(),
        1
    );
}

#[test]
fn text_edits_change_a_variable_or_the_arguments_of_a_call() {
    // A variable's expression is replaced; the comments and the rest stay.
    let edited = set_variable(SCRIPT, "liquid", "s.volume > 100").unwrap();
    assert!(edited.contains("liquid = s.volume > 100  # traded"));
    assert!(lower(&edited).is_ok());
    assert!(set_variable(SCRIPT, "nothing", "1").is_err());

    // A condition is added after the last one, before the named arguments.
    let added = add_condition(SCRIPT, Call::Entry, "s.close > 10").unwrap();
    let lowered = lower(&added).unwrap();
    assert_eq!(
        lowered.filter.as_deref(),
        Some("s.volume > 0 & s.adj_close / rolling_max(s.adj_close, $w) >= 0.9 & s.close > 10")
    );
    let added = add_condition(SCRIPT, Call::ExitHeld, "s.close < 1").unwrap();
    assert!(
        lower(&added)
            .unwrap()
            .exit_held
            .unwrap()
            .ends_with("| s.close < 1")
    );
    // The market's Exit is its own call (here a new line).
    let added = add_condition(SCRIPT, Call::Exit, "s.close < 1").unwrap();
    assert_eq!(lower(&added).unwrap().exit, "s.close < 1");
    // A call the script lacks is appended.
    let added = add_condition(SCRIPT, Call::Select, "s.close > 10").unwrap();
    assert_eq!(
        lower(&added).unwrap().selection.as_deref(),
        Some("s.close > 10")
    );

    // A condition is dropped by its variable's name or by its text.
    let dropped = drop_condition(SCRIPT, Call::Entry, "liquid").unwrap();
    assert_eq!(
        lower(&dropped).unwrap().filter.as_deref(),
        Some("s.adj_close / rolling_max(s.adj_close, $w) >= 0.9")
    );
    let dropped = drop_condition(SCRIPT, Call::ExitHeld, "losing").unwrap();
    assert_eq!(
        lower(&dropped).unwrap().exit_held.as_deref(),
        Some("s.adj_close < position.snap.tp")
    );
    let dropped = drop_condition(SCRIPT, Call::ExitHeld, "stop").unwrap();
    assert!(
        lower(&dropped)
            .unwrap()
            .exit_held
            .unwrap()
            .starts_with("position.bars_held")
    );
    assert!(drop_condition(SCRIPT, Call::ExitHeld, "liquid").is_err());
    // The two Exit calls are told apart: `stop` is held-only, not the market's.
    assert!(drop_condition(SCRIPT, Call::Exit, "stop").is_err());
    // The last condition before named arguments leaves no stray comma.
    let alone = "import primary jquants.equity.daily as s\nentry(s.close > 1, score = s.close, threshold = 0)\nexit(s.close < 1)\n";
    let dropped = drop_condition(alone, Call::Entry, "s.close > 1").unwrap();
    assert!(lower(&dropped).unwrap().filter.is_none());
    let added = add_condition(
        "import primary jquants.equity.daily as s\nentry(score = s.close, threshold = 0)\nexit(s.close < 1)\n",
        Call::Entry,
        "s.volume > 0",
    )
    .unwrap();
    assert_eq!(
        lower(&added).unwrap().filter.as_deref(),
        Some("s.volume > 0")
    );
}

#[test]
fn dropping_a_condition_keeps_the_named_arguments_around_it() {
    let head = "import primary jquants.equity.daily as s\n";
    let exit = "exit(s.close < 1)\n";
    let mixed =
        format!("{head}entry(s.volume > 1, score = s.close, threshold = 0.5, s.close > 2)\n{exit}");
    // The first condition goes with the comma after it; `score` and `threshold` stay.
    let dropped = drop_condition(&mixed, Call::Entry, "s.volume > 1").unwrap();
    assert_eq!(
        dropped,
        format!("{head}entry(score = s.close, threshold = 0.5, s.close > 2)\n{exit}")
    );
    let lowered = lower(&dropped).unwrap();
    assert_eq!(lowered.filter.as_deref(), Some("s.close > 2"));
    assert_eq!(lowered.entry, "s.close");
    // The last one goes with the comma before it.
    let dropped = drop_condition(&mixed, Call::Entry, "s.close > 2").unwrap();
    assert_eq!(
        dropped,
        format!("{head}entry(s.volume > 1, score = s.close, threshold = 0.5)\n{exit}")
    );
    assert_eq!(
        lower(&dropped).unwrap().filter.as_deref(),
        Some("s.volume > 1")
    );
    // The only condition, after the named arguments: no comma is left behind.
    let tail = format!("{head}entry(score = s.close, threshold = 0.5, s.close > 2)\n{exit}");
    let dropped = drop_condition(&tail, Call::Entry, "s.close > 2").unwrap();
    assert_eq!(
        dropped,
        format!("{head}entry(score = s.close, threshold = 0.5)\n{exit}")
    );
    assert!(lower(&dropped).unwrap().filter.is_none());
}

#[test]
fn dropping_a_condition_next_to_a_comment_leaves_no_comma() {
    let head = "import primary jquants.equity.daily as s\n";
    let exit = "exit(s.close < 1)\n";
    // A comment after the first condition, the comma on the next line.
    let script = format!("{head}entry(\n  s.volume > 1 # liquid\n  , s.close > 2\n)\n{exit}");
    let dropped = drop_condition(&script, Call::Entry, "s.volume > 1").unwrap();
    let lowered = lower(&dropped).unwrap();
    assert_eq!(lowered.filter.as_deref(), Some("s.close > 2"), "{dropped}");
    assert!(
        !dropped.contains(", ,") && !dropped.contains("(,"),
        "{dropped}"
    );
    // A comment between the comma and the last condition.
    let script = format!("{head}entry(\n  s.volume > 1, # then\n  s.close > 2\n)\n{exit}");
    let dropped = drop_condition(&script, Call::Entry, "s.close > 2").unwrap();
    assert_eq!(
        lower(&dropped).unwrap().filter.as_deref(),
        Some("s.volume > 1"),
        "{dropped}"
    );
    assert!(
        !dropped.contains(",\n)") && !dropped.contains(", )"),
        "{dropped}"
    );
}

const HEAD: &str = "import primary jquants.equity.daily as s\n";
const TAIL: &str = "entry(spike)\nexit(s.close < 1)\n";

#[test]
fn a_comment_attribute_belongs_to_the_variable_after_it_and_changes_nothing_else() {
    // Between the attribute and its variable only blanks, comments and (for a variable written
    // over several lines) the variable's own lines; the text may hold `#` and parentheses.
    let with = format!(
        "{HEAD}@comment \"5日平均の2倍以上(出来高 # 急増)\"\n\n# a note\nspike = (s.volume >\n  2 * rolling_mean(s.volume, 5))\nother = s.close > 1\n{TAIL}"
    );
    let without = format!(
        "{HEAD}spike = (s.volume >\n  2 * rolling_mean(s.volume, 5))\nother = s.close > 1\n{TAIL}"
    );
    let a = lower(&with).unwrap();
    let b = lower(&without).unwrap();
    assert_eq!(a.definition(), b.definition());
    assert_eq!(a.declarations, b.declarations);
    let comment = |name: &str| {
        a.variables
            .iter()
            .find(|v| v.name == name)
            .unwrap()
            .comment
            .clone()
    };
    assert_eq!(
        comment("spike").as_deref(),
        Some("5日平均の2倍以上(出来高 # 急増)")
    );
    assert_eq!(comment("other"), None);
    assert!(b.variables.iter().all(|v| v.comment.is_none()));
    // The comment is kept apart from the `#` comments.
    assert_eq!(a.annotations.len(), 1);
}

#[test]
fn a_misplaced_or_malformed_attribute_is_refused() {
    let code = |script: String| lower(&script).unwrap_err().code;
    let spike = "spike = s.close > 1\n";
    for (script, expected) in [
        // An attribute the script does not know.
        (
            format!("{HEAD}@width \"x\"\n{spike}{TAIL}"),
            "STRATEGY_SCRIPT_ATTRIBUTE_UNKNOWN",
        ),
        (
            format!("{HEAD}@chart\n{spike}{TAIL}"),
            "STRATEGY_SCRIPT_ATTRIBUTE_UNKNOWN",
        ),
        // The same attribute twice on one variable.
        (
            format!("{HEAD}@comment \"a\"\n@comment \"b\"\n{spike}{TAIL}"),
            "STRATEGY_SCRIPT_ATTRIBUTE_DUPLICATE",
        ),
        // Followed by something other than a variable, or by nothing.
        (
            format!("{HEAD}{spike}@comment \"a\"\n{TAIL}"),
            "STRATEGY_SCRIPT_ATTRIBUTE_TARGET",
        ),
        (
            format!("{HEAD}{spike}{TAIL}@comment \"a\"\n"),
            "STRATEGY_SCRIPT_ATTRIBUTE_TARGET",
        ),
        (
            format!("@comment \"a\"\n{HEAD}{spike}{TAIL}"),
            "STRATEGY_SCRIPT_ATTRIBUTE_TARGET",
        ),
        // Not a one-line string, empty, or too long.
        (
            format!("{HEAD}@comment a\n{spike}{TAIL}"),
            "STRATEGY_SCRIPT_ATTRIBUTE_VALUE",
        ),
        (
            format!("{HEAD}@comment\n{spike}{TAIL}"),
            "STRATEGY_SCRIPT_ATTRIBUTE_VALUE",
        ),
        (
            format!("{HEAD}@comment \"a\n{spike}{TAIL}"),
            "STRATEGY_SCRIPT_ATTRIBUTE_VALUE",
        ),
        (
            format!("{HEAD}@comment \"a\" \"b\"\n{spike}{TAIL}"),
            "STRATEGY_SCRIPT_ATTRIBUTE_VALUE",
        ),
        (
            format!("{HEAD}@comment \"  \"\n{spike}{TAIL}"),
            "STRATEGY_SCRIPT_ATTRIBUTE_VALUE",
        ),
        (
            format!("{HEAD}@comment \"{}\"\n{spike}{TAIL}", "あ".repeat(201)),
            "STRATEGY_SCRIPT_ATTRIBUTE_VALUE",
        ),
    ] {
        assert_eq!(code(script.clone()), expected, "{script}");
    }
    // The longest comment fits.
    let longest = format!("{HEAD}@comment \"{}\"\n{spike}{TAIL}", "あ".repeat(200));
    assert!(lower(&longest).is_ok());
}

#[test]
fn label_and_color_attributes_style_a_chart_line_and_change_nothing_else() {
    let styled = "\
import primary jquants.equity.daily as s
@label \"短期EMA\"
@color \"Purple\"
ema_fast = ema(s.adj_close, 12, start=first)
@color \"#BE185D\"
ema_slow = ema(s.adj_close, 26, start=first)
plain = ema(s.adj_close, 5, start=first)
entry(s.close > 0)
exit(s.close < 1)
chart(ema_fast, ema_slow, plain, ema(s.adj_close, 3, start=first), bars = ema_fast - ema_slow, pane = true)
";
    let bare: String = styled
        .lines()
        .filter(|line| !line.starts_with('@'))
        .collect::<Vec<_>>()
        .join("\n");
    let a = lower(styled).unwrap();
    let b = lower(&bare).unwrap();
    // Attributes are not part of what the script means.
    assert_eq!(a.definition(), b.definition());
    assert_eq!(a.declarations, b.declarations);
    let look = |series: &qrp_strategy::script::ChartSeries| {
        (
            series.name.clone(),
            series.label.clone(),
            series.color.clone(),
        )
    };
    let lines: Vec<_> = a.charts[0].lines.iter().map(look).collect();
    assert_eq!(
        lines,
        [
            (
                "ema_fast".to_owned(),
                Some("短期EMA".to_owned()),
                Some("purple".to_owned())
            ),
            ("ema_slow".to_owned(), None, Some("#be185d".to_owned())),
            ("plain".to_owned(), None, None),
            ("ema(s.adj_close, 3, start=first)".to_owned(), None, None),
        ]
    );
    // The bars are an expression, not a bare variable: no style.
    assert_eq!(
        a.charts[0].bars.as_ref().map(look).map(|l| (l.1, l.2)),
        Some((None, None))
    );
    assert!(
        b.charts[0]
            .lines
            .iter()
            .all(|l| l.label.is_none() && l.color.is_none())
    );
    // The variables report them too.
    let fast = a.variables.iter().find(|v| v.name == "ema_fast").unwrap();
    assert_eq!(fast.label.as_deref(), Some("短期EMA"));
    assert_eq!(fast.color.as_deref(), Some("purple"));
}

#[test]
fn a_bad_label_or_color_is_refused() {
    let code = |script: String| lower(&script).unwrap_err().code;
    let spike = "spike = s.close > 1\n";
    for script in [
        format!("{HEAD}@color \"mauve\"\n{spike}{TAIL}"),
        format!("{HEAD}@color \"#12345\"\n{spike}{TAIL}"),
        format!("{HEAD}@color \"#12345g\"\n{spike}{TAIL}"),
        format!("{HEAD}@color purple\n{spike}{TAIL}"),
        format!("{HEAD}@label \"{}\"\n{spike}{TAIL}", "あ".repeat(41)),
        format!("{HEAD}@label \"  \"\n{spike}{TAIL}"),
    ] {
        assert_eq!(
            code(script.clone()),
            "STRATEGY_SCRIPT_ATTRIBUTE_VALUE",
            "{script}"
        );
    }
    for script in [
        format!("{HEAD}@label \"a\"\n@label \"b\"\n{spike}{TAIL}"),
        format!("{HEAD}@color \"red\"\n@color \"blue\"\n{spike}{TAIL}"),
    ] {
        assert_eq!(
            code(script.clone()),
            "STRATEGY_SCRIPT_ATTRIBUTE_DUPLICATE",
            "{script}"
        );
    }
    // Blue and orange are the user's to write (the automatic colours avoid them).
    for colour in ["blue", "orange", "#1f6fb5"] {
        let script = format!("{HEAD}@color \"{colour}\"\n{spike}{TAIL}");
        assert!(lower(&script).is_ok(), "{script}");
    }
    // The longest label fits; the three attributes together on one variable too.
    let longest = format!("{HEAD}@label \"{}\"\n{spike}{TAIL}", "あ".repeat(40));
    assert!(lower(&longest).is_ok());
    let all = format!("{HEAD}@comment \"c\"\n@label \"l\"\n@color \"gray\"\n{spike}{TAIL}");
    assert!(lower(&all).is_ok());
}

const MACD_SCRIPT: &str = "\
import primary jquants.equity.daily as s
ema_fast = ema(s.adj_close, 12, start=first)
ema_slow = ema(s.adj_close, 26, start=first)
macd_line = ema_fast - ema_slow
macd_signal = ema(macd_line, 9, start=first)
macd_hist = macd_line - macd_signal
momentum = pct_change(s.adj_close, 20)

entry(momentum > 0.1)
exit_held(s.close < position.entry_price * 0.9)

chart(ema_fast, ema_slow)
chart(macd_line, macd_signal, bars = macd_hist, hline = 0, pane = true)
chart(s.adj_volume, axis = log, pane = true, ymin = 1)
";

#[test]
fn chart_statements_are_not_part_of_the_definition() {
    let plain = MACD_SCRIPT
        .lines()
        .filter(|line| !line.starts_with("chart("))
        .collect::<Vec<_>>()
        .join("\n");
    let with = lower(MACD_SCRIPT).unwrap();
    let without = lower(&plain).unwrap();
    // The roles, the declarations and so the definition (its ids, the plans, the stores' keys)
    // are the ones of the script without the statements.
    assert_eq!(with.definition(), without.definition());
    assert!(without.charts.is_empty());
    assert_eq!(with.charts.len(), 3);
    assert_eq!(with.arguments.len(), without.arguments.len());
    // The variables the statements use are used (no "unused" note for them).
    assert_eq!(
        with.unused().map(|v| v.name.as_str()).collect::<Vec<_>>(),
        Vec::<&str>::new()
    );
    assert_eq!(
        without
            .unused()
            .map(|v| v.name.as_str())
            .collect::<Vec<_>>(),
        vec!["macd_hist"]
    );
    // Four statements more on the screen's call sites.
    assert_eq!(
        with.call_sites
            .iter()
            .filter(|site| site.call == Call::Chart)
            .count(),
        3
    );
}

#[test]
fn a_chart_statement_has_its_lines_bars_and_axis() {
    let lowered = lower(MACD_SCRIPT).unwrap();
    let [overlay, pane, volume] = &lowered.charts[..] else {
        panic!("three statements");
    };
    assert!(!overlay.pane && overlay.bars.is_none());
    // A bare variable is named by the variable, the expression is the expanded one.
    let names: Vec<_> = overlay.lines.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, vec!["ema_fast", "ema_slow"]);
    assert_eq!(
        overlay.lines[0].expanded,
        "ema(s.adj_close, 12, start=first)"
    );
    assert!(pane.pane && pane.hline == Some(0.0) && !pane.log);
    assert_eq!(
        pane.lines
            .iter()
            .map(|l| l.name.as_str())
            .collect::<Vec<_>>(),
        vec!["macd_line", "macd_signal"]
    );
    assert_eq!(pane.bars.as_ref().unwrap().name, "macd_hist");
    // Not a variable: the expression as written names the line.
    assert_eq!(volume.lines[0].name, "s.adj_volume");
    assert!(volume.log && volume.ymin == Some(1.0) && volume.ymax.is_none());
    // Where each expression is written.
    let chars: Vec<char> = MACD_SCRIPT.chars().collect();
    let text: String = chars
        [pane.bars.as_ref().unwrap().span.start..pane.bars.as_ref().unwrap().span.end]
        .iter()
        .collect();
    assert_eq!(text, "macd_hist");
}

#[test]
fn a_bad_chart_statement_is_refused_where_it_is_written() {
    let wrap = |chart: &str| {
        format!(
            "import primary jquants.equity.daily as s\nlow = s.close < 100\nentry(low)\nexit(s.close > 1)\n{chart}\n"
        )
    };
    for (chart, code) in [
        ("chart()", "STRATEGY_SCRIPT_CHART"),
        ("chart(s.close, bars = s.volume)", "STRATEGY_SCRIPT_CHART"),
        ("chart(s.close, hline = 1)", "STRATEGY_SCRIPT_CHART"),
        ("chart(s.volume, pane = yes)", "STRATEGY_SCRIPT_CHART"),
        (
            "chart(s.volume, pane = true, axis = sqrt)",
            "STRATEGY_SCRIPT_CHART",
        ),
        (
            "chart(s.volume, pane = true, ymin = a)",
            "STRATEGY_SCRIPT_CHART",
        ),
        (
            "chart(s.volume, pane = true, ymin = 5, ymax = 1)",
            "STRATEGY_SCRIPT_CHART",
        ),
        (
            "chart(s.volume, pane = true, pane = true)",
            "STRATEGY_SCRIPT_CHART",
        ),
        ("chart(s.volume, color = 1)", "STRATEGY_SCRIPT_CHART"),
        (
            "chart(position.entry_price, pane = true)",
            "DSL_POSITION_CONTEXT_ROLE",
        ),
        (
            "chart(later, pane = true)\nlater = s.close",
            "STRATEGY_SCRIPT_USE_BEFORE_DEFINITION",
        ),
    ] {
        let error = lower(&wrap(chart)).unwrap_err();
        assert_eq!(error.code, code, "{chart}");
    }
    // The words of the statement are not variable names.
    for name in ["chart", "pane", "bars", "axis", "hline", "ymin", "ymax"] {
        let script = format!(
            "import primary jquants.equity.daily as s\n{name} = s.close > 1\nentry({name})\nexit(s.close > 1)\n"
        );
        assert_eq!(
            lower(&script).unwrap_err().code,
            "STRATEGY_SCRIPT_NAME_COLLISION",
            "{name}"
        );
    }
    // The statements and their series are limited.
    let many = (0..9)
        .map(|_| "chart(s.close)")
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        lower(&wrap(&many)).unwrap_err().code,
        "STRATEGY_SCRIPT_CHART"
    );
    let wide = format!(
        "chart(pane = true, bars = s.volume, {})",
        (0..24).map(|_| "s.volume").collect::<Vec<_>>().join(", ")
    );
    assert_eq!(
        lower(&wrap(&wide)).unwrap_err().code,
        "STRATEGY_SCRIPT_CHART"
    );
}

#[test]
fn the_exit_has_two_calls_and_exit_does_not_read_the_position() {
    let head = "import primary jquants.equity.daily as s\nentry(score = s.close, threshold = 0)\n";
    // `exit` is the market's: a term that reads the position is refused, with where it goes.
    let refused = lower(&format!("{head}exit(position.bars_held >= 3)\n")).unwrap_err();
    assert_eq!(refused.code, "DSL_POSITION_CONTEXT_ROLE");
    assert!(refused.message.contains("exit_held"), "{}", refused.message);
    // `exit_held` alone is an Exit; both together are one column each.
    let held = lower(&format!("{head}exit_held(position.bars_held >= 3)\n")).unwrap();
    assert_eq!(held.exit, "");
    assert_eq!(held.exit_held.as_deref(), Some("position.bars_held >= 3"));
    let both = lower(&format!(
        "{head}exit(s.close < 1)\nexit_held(position.bars_held >= 3, s.close > position.entry_price * 2)\n"
    ))
    .unwrap();
    assert_eq!(both.exit, "s.close < 1");
    assert_eq!(
        both.exit_held.as_deref(),
        Some("position.bars_held >= 3 | s.close > position.entry_price * 2")
    );
    // Neither is refused.
    assert!(lower(head).is_err());
    // Lifted again, the same two calls.
    let again = lower(&qrp_strategy::script::lift(&both.definition())).unwrap();
    assert_eq!((again.exit, again.exit_held), (both.exit, both.exit_held));
}

#[test]
fn a_script_saved_before_the_split_is_written_again_by_its_terms() {
    use qrp_strategy::script::split_exit;
    let head = "import primary jquants.equity.daily as s\nentry(score = s.close, threshold = 0)\n";
    // Already lowers: nothing to do.
    assert_eq!(
        split_exit(&format!("{head}exit_held(position.bars_held >= 3)\n")).unwrap(),
        None
    );
    assert_eq!(
        split_exit(&format!("{head}exit(s.close < 1)\n")).unwrap(),
        None
    );
    // Only terms that read the position: the call is renamed as written (results do not change).
    let only = split_exit(&format!(
        "{head}exit(position.bars_held >= 3, s.close < position.entry_price)\n"
    ))
    .unwrap()
    .unwrap();
    assert_eq!(
        only.script,
        format!("{head}exit_held(position.bars_held >= 3, s.close < position.entry_price)\n")
    );
    assert!(!only.changes_results && only.market.is_empty());
    // A term of the market beside one that reads the position: results may change.
    let mixed = split_exit(&format!(
        "{head}exit(s.close < 1, position.bars_held >= 3)\n"
    ))
    .unwrap()
    .unwrap();
    assert_eq!(
        mixed.script,
        format!("{head}exit(s.close < 1)\nexit_held(position.bars_held >= 3)\n")
    );
    assert_eq!(mixed.market, vec!["s.close < 1"]);
    assert_eq!(mixed.held, vec!["position.bars_held >= 3"]);
    assert!(mixed.changes_results);
    // A `|` inside an argument is split by term, a variable that reads the position counts,
    // a parenthesized or `&` term is one term, and the Signal stays in `exit`.
    let text = format!(
        "{head}stop = s.close < position.entry_price * 0.9\n\
         exit(stop, (s.volume < 10 & position.bars_held >= 2) | s.volume > 99 | s.close < 1, signal = s.close, threshold = 9)\n"
    );
    let split = split_exit(&text).unwrap().unwrap();
    assert_eq!(split.market, vec!["s.volume > 99", "s.close < 1"]);
    assert_eq!(
        split.held,
        vec!["stop", "(s.volume < 10 & position.bars_held >= 2)"]
    );
    assert!(split.signal && split.changes_results);
    assert!(split.script.contains("exit(s.volume > 99, s.close < 1, signal = s.close, threshold = 9)\nexit_held(stop, (s.volume < 10 & position.bars_held >= 2))"));
    // It lowers, and what the Exit says is the same terms.
    let lowered = lower(&split.script).unwrap();
    assert_eq!(lowered.exit, "s.volume > 99 | s.close < 1");
    assert_eq!(
        lowered.exit_held.as_deref(),
        Some("s.close < position.entry_price * 0.9 | (s.volume < 10 & position.bars_held >= 2)")
    );
    // Written again, it is not split a second time.
    assert_eq!(split_exit(&split.script).unwrap(), None);
    // A comment inside the old call is told as lost; one beside it stays.
    let commented = split_exit(&format!(
        "{head}exit(s.close < 1,  # market\n     position.bars_held >= 3)  # after\n"
    ))
    .unwrap()
    .unwrap();
    assert!(commented.comments_lost);
    assert!(commented.script.contains("# after"));
}

#[test]
fn a_field_with_the_name_of_a_variable_that_reads_the_position_stays_in_exit() {
    use qrp_strategy::script::split_exit;
    let head = "import primary jquants.equity.daily as s\nentry(score = s.close, threshold = 0)\n";
    // `close` is a variable that reads the position; `s.close` is a field, a term of the market.
    let split = split_exit(&format!(
        "{head}close = position.bars_held >= 5\nexit(close, s.close < 90)\n"
    ))
    .unwrap()
    .unwrap();
    assert_eq!(split.held, vec!["close"]);
    assert_eq!(split.market, vec!["s.close < 90"]);
}

/// `universe(…)` is a role beside `entry` and `exit`: its terms are all required, and the
/// lowered definition's primary import carries them (docs/spec/dsl.md §5).
#[test]
fn universe_is_a_role_that_restricts_the_primary_import() {
    let script = "\
import primary jquants.equity.daily as s
universe(market_in(112, 111), sector_in(3100, 3050), scale_in(large70, core30),
         price_max(5000), price_min(500))
entry(s.volume > 0)
exit(s.close < 1)
";
    let lowered = lower(script).unwrap();
    assert_eq!(
        lowered.declarations,
        "import primary jquants.equity.daily as s markets 111,112 sectors 3050,3100 scales core30,large70 price 500..5000"
    );
    let definition = lowered.definition();
    let restriction = definition.restriction();
    assert_eq!(restriction.markets.codes(), vec![111, 112]);
    assert_eq!(restriction.sectors.codes(), vec!["3050", "3100"]);
    assert_eq!(restriction.scales.words(), vec!["core30", "large70"]);
    assert_eq!(restriction.band.lo(), Some(500.0));
    assert_eq!(restriction.band.hi(), Some(5000.0));
    Strategy::compile(&definition, &[]).unwrap();
    // Without the call (or with every value of every axis) the population is not restricted.
    let plain =
        lower("import primary jquants.equity.daily as s\nentry(s.volume > 0)\nexit(s.close < 1)\n")
            .unwrap();
    assert_eq!(
        plain.declarations,
        "import primary jquants.equity.daily as s"
    );
    let empty = lower("import primary jquants.equity.daily as s\nuniverse()\nentry(s.volume > 0)\nexit(s.close < 1)\n").unwrap();
    assert_eq!(empty.declarations, plain.declarations);
    let every = lower("import primary jquants.equity.daily as s\nuniverse(market_in(111, 112, 113))\nentry(s.volume > 0)\nexit(s.close < 1)\n").unwrap();
    assert_eq!(every.declarations, plain.declarations);
}

#[test]
fn a_bad_universe_is_refused_with_its_reason() {
    let with = |universe: &str| {
        lower(&format!(
            "import primary jquants.equity.daily as s\n{universe}\nentry(s.volume > 0)\nexit(s.close < 1)\n"
        ))
    };
    for (universe, code) in [
        ("universe(market_in(114))", "STRATEGY_UNIVERSE_TERM"),
        ("universe(sector_in(9999))", "STRATEGY_UNIVERSE_TERM"),
        ("universe(scale_in(huge))", "STRATEGY_UNIVERSE_TERM"),
        ("universe(price_min(0))", "STRATEGY_UNIVERSE_TERM"),
        (
            "universe(price_min(9), price_max(5))",
            "STRATEGY_UNIVERSE_TERM",
        ),
        (
            "universe(market_in(111), market_in(112))",
            "STRATEGY_UNIVERSE_TERM",
        ),
        ("universe(market_in(111),)", "STRATEGY_SCRIPT_ARGUMENT"),
        (
            "universe(market_in(111))\nuniverse(price_max(5))",
            "STRATEGY_SCRIPT_CALL",
        ),
    ] {
        let error = with(universe).unwrap_err();
        assert_eq!(error.code, code, "{universe}: {}", error.message);
    }
    // The old clauses on an import line are gone from the script.
    for clause in [
        "markets 111",
        "sectors 3050",
        "scales core30",
        "price ..1000",
    ] {
        let error = lower(&format!(
            "import primary jquants.equity.daily as s {clause}\nentry(s.volume > 0)\nexit(s.close < 1)\n"
        ))
        .unwrap_err();
        assert_eq!(error.code, "STRATEGY_UNIVERSE_CLAUSE", "{clause}");
    }
    // A universe needs a primary import.
    let error = lower(
        "import jquants.equity.daily as s\nuniverse(market_in(111))\nentry(s.volume > 0)\nexit(s.close < 1)\n",
    )
    .unwrap_err();
    assert_eq!(error.code, "STRATEGY_UNIVERSE_NO_PRIMARY");
}

#[test]
fn dynamic_terms_of_universe_are_conditions_of_the_declarations() {
    let script = "\
import primary jquants.equity.daily as s
import jquants.classification.sector33 as g
$n: 50
big = s.market_cap
universe(market_in(111), s.turnover > 1e8, group_top_n(big, g, $n))
entry(s.volume > 0)
exit(s.close < 1)
";
    let lowered = lower(script).unwrap();
    assert_eq!(
        lowered.declarations,
        "$n: 50\nimport primary jquants.equity.daily as s markets 111\nimport jquants.classification.sector33 as g\nuniverse s.turnover > 1e8\nuniverse group_top_n((s.market_cap), g, $n)"
    );
    let definition = lowered.definition();
    let strategy = Strategy::compile(&definition, &[]).unwrap_or_else(|d| panic!("{d:?}"));
    // Every role carries the same population; the import of the group key and the parameter
    // used only there are used.
    assert!(strategy.population_digest().is_some());
    let plain = Strategy::compile(
        &lower(
            "import primary jquants.equity.daily as s\nentry(s.volume > 0)\nexit(s.close < 1)\n",
        )
        .unwrap()
        .definition(),
        &[],
    )
    .unwrap();
    assert!(plain.population_digest().is_none());
    assert_eq!(strategy.restriction().markets.codes(), vec![111]);
    // A term that is not a condition of each instrument, or does not compile, is refused.
    let refused = |term: &str| {
        let script = format!(
            "import primary jquants.equity.daily as s\nuniverse({term})\nentry(s.volume > 0)\nexit(s.close < 1)\n"
        );
        let definition = lower(&script).unwrap().definition();
        Strategy::compile(&definition, &[]).unwrap_err()
    };
    assert_eq!(
        refused("s.close")[0].diagnostic.code,
        "DSL_UNIVERSE_TERM_TYPE"
    );
    assert_eq!(
        refused("nothing(s.close)")[0].diagnostic.code,
        "DSL_UNKNOWN_FUNCTION"
    );
    // A term spread over lines, or a position, is refused.
    let error = lower(
        "import primary jquants.equity.daily as s\nuniverse(s.close >\n 1)\nentry(s.volume > 0)\nexit(s.close < 1)\n",
    )
    .unwrap_err();
    assert_eq!(error.code, "STRATEGY_UNIVERSE_TERM");
    assert!(
        refused("position.bars_held > 1")[0]
            .diagnostic
            .code
            .starts_with("DSL_")
    );
}

/// `@range from..to` before a numeric parameter is the range a search varies it over: kept
/// as written, and nothing of what the script means.
#[test]
fn a_range_before_a_parameter_is_kept_and_means_nothing() {
    let rest = "import primary jquants.equity.daily as s\nentry(s.close > 1)\nexit(s.close < 1)\n";
    let plain = format!("$w: 5\n$ratio: 0.5\n{rest}");
    let ranged = format!(
        "@comment \"見る日数\"\n@range 3..40\n$w: 5\n# 割合\n@range 0.1..0.9\n@comment \"割合\"\n$ratio: 0.5\n{rest}"
    );
    let a = lower(&plain).unwrap();
    let b = lower(&ranged).unwrap();
    assert!(a.parameter_ranges.is_empty());
    assert_eq!(
        b.parameter_ranges,
        [
            ("w".to_owned(), "3".to_owned(), "40".to_owned()),
            ("ratio".to_owned(), "0.1".to_owned(), "0.9".to_owned()),
        ]
    );
    assert_eq!(
        b.parameter_comments,
        [
            ("w".to_owned(), "見る日数".to_owned()),
            ("ratio".to_owned(), "割合".to_owned()),
        ]
    );
    assert_eq!(a.declarations, b.declarations);
    assert_eq!(a.definition(), b.definition());
    let refused = |script: String| lower(&script).unwrap_err().code;
    for (script, code) in [
        (
            format!("@range 40..3\n$w: 5\n{rest}"),
            "STRATEGY_SCRIPT_ATTRIBUTE_VALUE",
        ),
        (
            format!("@range 3\n$w: 5\n{rest}"),
            "STRATEGY_SCRIPT_ATTRIBUTE_VALUE",
        ),
        (
            format!("@range \"3..40\"\n$w: 5\n{rest}"),
            "STRATEGY_SCRIPT_ATTRIBUTE_VALUE",
        ),
        (
            format!("@range 3..40\n@range 3..41\n$w: 5\n{rest}"),
            "STRATEGY_SCRIPT_ATTRIBUTE_DUPLICATE",
        ),
        // Not before a number: a truth value, a variable, the end.
        (
            format!("@range 0..1\n$on: true\n{rest}"),
            "STRATEGY_SCRIPT_ATTRIBUTE_TARGET",
        ),
        (
            "$w: 5\nimport primary jquants.equity.daily as s\n@range 3..40\nv = s.close\nentry(v > 1)\nexit(v < 1)\n".to_owned(),
            "STRATEGY_SCRIPT_ATTRIBUTE_TARGET",
        ),
        (
            format!("$w: 5\n{rest}@range 3..40\n"),
            "STRATEGY_SCRIPT_ATTRIBUTE_TARGET",
        ),
    ] {
        assert_eq!(refused(script.clone()), code, "{script}");
    }
}

#[test]
fn a_comment_before_a_parameter_is_a_note_that_means_nothing() {
    let plain =
        "$w: 5\nimport primary jquants.equity.daily as s\nentry(s.close > 1)\nexit(s.close < 1)\n";
    let noted = "@comment \"見る日数\"\n$w: 5\nimport primary jquants.equity.daily as s\nentry(s.close > 1)\nexit(s.close < 1)\n";
    let a = lower(plain).unwrap();
    let b = lower(noted).unwrap();
    assert_eq!(
        b.parameter_comments,
        [("w".to_owned(), "見る日数".to_owned())]
    );
    assert!(a.parameter_comments.is_empty());
    // The definition is the same as without the note.
    assert_eq!(a.declarations, b.declarations);
    assert_eq!(a.definition(), b.definition());
    // Only a comment may stand before a parameter.
    let label = "@label \"x\"\n$w: 5\nimport primary jquants.equity.daily as s\nentry(s.close > 1)\nexit(s.close < 1)\n";
    assert_eq!(
        lower(label).err().map(|e| e.code),
        Some("STRATEGY_SCRIPT_ATTRIBUTE_TARGET")
    );
}

const STAGED: &str = "\
import primary jquants.equity.daily as s
entry(s.volume > 0)
exit(s.close < 1)
exit1(s.close > 5 | s.close > 6, ratio = 0.3)
exit2(position.bars_held >= 3)
exit3(s.close > 9, ratio = 0.2)
";

#[test]
fn later_stages_are_one_exit1_guarded_by_the_stages_sold() {
    let lowered = lower(STAGED).unwrap();
    // Each stage's conditions hold only once the stages before it are sold (`position.stage`
    // counts them); the role is the condition of the stage next to sell.
    assert_eq!(
        lowered.exit1.as_deref(),
        Some(
            "position.stage == 0 & (s.close > 5 | s.close > 6) | position.stage == 1 & position.bars_held >= 3 | position.stage == 2 & s.close > 9"
        )
    );
    assert_eq!(lowered.exit1_ratio, Some(0.3));
    assert_eq!(lowered.exit_more_ratios, vec![None, Some(0.2)]);
    let definition = lowered.definition();
    assert_eq!(definition.exit_more_ratios, vec![None, Some(0.2)]);
    // It is checked as a Strategy, with three stages.
    let strategy = Strategy::compile(&definition, &[]).expect("a staged Exit compiles");
    assert_eq!(strategy.allocation.exit_stages, 3);
    assert_eq!(strategy.allocation.exit1_ratio, Some(0.3));
    assert_eq!(
        strategy.allocation.exit_more_ratios,
        [None, Some(0.2), None]
    );
}

#[test]
fn a_one_stage_exit_is_lowered_as_it_always_was() {
    let script = STAGED
        .replace("exit2(position.bars_held >= 3)\n", "")
        .replace("exit3(s.close > 9, ratio = 0.2)\n", "");
    let lowered = lower(&script).unwrap();
    assert_eq!(
        lowered.exit1.as_deref(),
        Some("(s.close > 5 | s.close > 6)")
    );
    assert!(lowered.exit_more_ratios.is_empty());
    let strategy = Strategy::compile(&lowered.definition(), &[]).unwrap();
    assert_eq!(strategy.allocation.exit_stages, 1);
}

#[test]
fn a_stage_needs_the_stage_before_it() {
    let skipped = "\
import primary jquants.equity.daily as s
entry(s.volume > 0)
exit(s.close < 1)
exit1(s.close > 5)
exit3(s.close > 9)
";
    let error = lower(skipped).unwrap_err();
    assert_eq!(error.code, "STRATEGY_EXIT_STAGE_ORDER");
    assert!(error.message.contains("exit3") && error.message.contains("exit2"));
    let alone = "\
import primary jquants.equity.daily as s
entry(s.volume > 0)
exit(s.close < 1)
exit2(s.close > 9)
";
    assert_eq!(lower(alone).unwrap_err().code, "STRATEGY_EXIT_STAGE_ORDER");
    // `position` is read in every stage; an `exit` may not.
    let held = "\
import primary jquants.equity.daily as s
entry(s.volume > 0)
exit(position.bars_held > 1)
exit1(s.close > 5)
";
    assert!(lower(held).is_err());
}

#[test]
fn a_ratio_of_a_later_stage_is_checked_like_the_first() {
    let mut lowered = lower(STAGED).unwrap();
    lowered.exit_more_ratios = vec![Some(1.5), None];
    let found = Strategy::compile(&lowered.definition(), &[]).unwrap_err();
    assert!(
        found
            .iter()
            .any(|d| d.diagnostic.code == "STRATEGY_EXIT1_RATIO")
    );
}

const CHART_ONLY: &str = "\
$rsi_bars: 14
import primary jquants.equity.daily as s
rsi14 = rolling_mean(s.adj_close, $rsi_bars)
entry(s.close > 0)
exit(s.close < 1)
chart(rsi14, pane = true)
";

/// A parameter that only a `chart(…)` reads (`$rsi_bars` above) is used: the Strategy compiles
/// with it declared (旧Issue 2185: the editor's RSI snippet). It is declared and can be bound,
/// but no run reads it (`parameters_unread`, which the value-sweep axes follow), and the
/// definition says so in `chart_reads`.
#[test]
fn a_parameter_read_only_by_a_chart_is_used_and_still_unread_by_runs() {
    let lowered = lower(CHART_ONLY).unwrap();
    let definition = lowered.definition();
    assert_eq!(definition.chart_reads, vec!["rsi_bars".to_owned()]);
    let strategy = Strategy::compile(&definition, &[]).unwrap_or_else(|d| panic!("{d:?}"));
    assert_eq!(strategy.parameter_names(), vec!["rsi_bars"]);
    assert_eq!(
        strategy.parameters_unread().into_iter().collect::<Vec<_>>(),
        vec!["rsi_bars"],
        "no role reads it: a sweep does not make it an axis by itself"
    );
    let bound = [("rsi_bars", qrp_dsl::ParamValue::Int(21))];
    Strategy::compile(&definition, &bound).unwrap_or_else(|d| panic!("{d:?}"));
    // The chart's own expression keeps the parameter, to be bound where it is drawn.
    assert!(lowered.charts[0].lines[0].expanded.contains("$rsi_bars"));
}

/// What no chart reads alone is still unused, and a parameter a role reads too leaves the
/// definition as it always was (`chart_reads` empty), so its copies and digests do not move.
#[test]
fn only_a_parameter_nothing_but_a_chart_reads_is_listed() {
    // Declared and read by nobody: still refused.
    let nobody = CHART_ONLY.replace("chart(rsi14, pane = true)", "chart(s.close)");
    let found = Strategy::compile(&lower(&nobody).unwrap().definition(), &[]).unwrap_err();
    assert_eq!(
        found.iter().map(|d| d.diagnostic.code).collect::<Vec<_>>(),
        vec!["DSL_UNUSED_PARAMETER"]
    );
    // Read by the Entry as well as the chart: not listed.
    let both = CHART_ONLY.replace("entry(s.close > 0)", "entry(s.adj_close > rsi14)");
    let definition = lower(&both).unwrap().definition();
    assert!(
        definition.chart_reads.is_empty(),
        "{:?}",
        definition.chart_reads
    );
    Strategy::compile(&definition, &[]).unwrap();
    // The script of the other tests (`$w` read by a role, no chart): none.
    assert!(lower(SCRIPT).unwrap().definition().chart_reads.is_empty());
    // A script with charts that read `$w`, which `near_high` reads too: none.
    let charted =
        format!("{SCRIPT}chart(near_high, rank_by)\nchart(rolling_max(s.adj_close, $w))\n");
    assert!(lower(&charted).unwrap().definition().chart_reads.is_empty());
}
