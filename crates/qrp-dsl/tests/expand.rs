//! Calls of saved Features expand to the expression written by hand (docs/spec/dsl.md §9).

use qrp_dsl::expand::{FeatureLookup, FeatureSource, Lookup, NoFeatures, expand};
use qrp_dsl::{Diagnostic, Mode, ParamValue, Program, Span};

struct Library(Vec<FeatureSource>);

impl Library {
    /// One Feature per name; its id is `f<n>` in order of first appearance.
    fn new(features: &[(&str, u32, &str)]) -> Library {
        let mut names: Vec<&str> = Vec::new();
        Library(
            features
                .iter()
                .map(|(name, version, source)| {
                    let n = match names.iter().position(|known| known == name) {
                        Some(n) => n,
                        None => {
                            names.push(name);
                            names.len() - 1
                        }
                    };
                    FeatureSource {
                        feature_id: format!("f{}", n + 1),
                        version: *version,
                        name: (*name).to_owned(),
                        source: (*source).to_owned(),
                        snapshots: Vec::new(),
                    }
                })
                .collect(),
        )
    }
}

impl FeatureLookup for Library {
    fn find(&self, name: &str, version: Option<u32>) -> Lookup {
        let named: Vec<&FeatureSource> = self.0.iter().filter(|f| f.name == name).collect();
        let mut ids: Vec<&str> = named.iter().map(|f| f.feature_id.as_str()).collect();
        ids.dedup();
        if ids.len() > 1 {
            return Lookup::Ambiguous;
        }
        let pick = match version {
            Some(v) => named.into_iter().find(|f| f.version == v),
            None => named.into_iter().max_by_key(|f| f.version),
        };
        pick.map_or(Lookup::NotFound, |f| Lookup::Found(f.clone()))
    }
}

const RSI_V1: &str = "$Period:14\ninput primary s: equity_bar\nwilder_mean(pct_change(s.adj_close, 1), $Period, start=first)";
const RSI_V2: &str = "$Period:14\ninput primary s: equity_bar\n100 * wilder_mean(pct_change(s.adj_close, 1), $Period, start=first)";
const BASKET: &str = "input primary s: equity_bar\ninput g: sector33\ngroup_mean(s.close, g)";

fn library() -> Library {
    Library::new(&[
        ("rsi", 1, RSI_V1),
        ("rsi", 2, RSI_V2),
        ("basket", 1, BASKET),
        ("market", 1, "input m: equity_bar\nmean(m.close)"),
        (
            "band",
            1,
            "$Th:0.5\ninput primary s: equity_bar\ns.close * $Th",
        ),
        (
            "flag",
            1,
            "$On:true\ninput primary s: equity_bar\n(s.close > 1) & $On",
        ),
    ])
}

const HEAD: &str = "import primary jquants.equity.daily as px\n";

fn expanded(source: &str) -> String {
    expand(source, Mode::Strategy, &library())
        .unwrap_or_else(|d| panic!("{d:?}"))
        .text
}

fn refused(source: &str) -> Diagnostic {
    expand(source, Mode::Strategy, &library())
        .expect_err("refused")
        .remove(0)
}

fn canonical(source: &str) -> String {
    Program::compile(source, Mode::Strategy, &[])
        .unwrap_or_else(|d| panic!("{source}: {d:?}"))
        .canonical()
        .to_owned()
}

#[test]
fn a_call_is_the_hand_written_expression() {
    let call = format!("{HEAD}rsi(px, Period=7) < 30");
    let by_hand =
        format!("{HEAD}100 * wilder_mean(pct_change(px.adj_close, 1), 7, start=first) < 30");
    let program = Program::compile(&expanded(&call), Mode::Strategy, &[]).unwrap();
    let hand = Program::compile(&by_hand, Mode::Strategy, &[]).unwrap();
    assert_eq!(program.canonical(), hand.canonical());
    assert_eq!(program.digest(), hand.digest());
}

#[test]
fn the_latest_version_is_the_default_and_a_version_can_be_named() {
    let latest = canonical(&expanded(&format!("{HEAD}rsi(px) < 30")));
    let two = canonical(&expanded(&format!("{HEAD}rsi@2(px) < 30")));
    let one = canonical(&expanded(&format!("{HEAD}rsi@1(px) < 30")));
    assert_eq!(latest, two);
    assert_ne!(latest, one);
    assert!(one.contains("wilder_mean(pct_change(px.adj_close, 1), 14, first)"));
}

#[test]
fn parameters_take_literals_defaults_and_the_callers_parameters() {
    let defaulted = canonical(&expanded(&format!("{HEAD}rsi@1(px) > 0")));
    let given = canonical(&expanded(&format!("{HEAD}rsi@1(px, Period=14) > 0")));
    assert_eq!(defaulted, given);

    // `$p` stays a parameter of the caller.
    let source = format!("$w:10\n{HEAD}rsi@1(px, Period=$w) > 0");
    let text = expand(&source, Mode::Strategy, &library()).unwrap().text;
    let program = Program::compile(&text, Mode::Strategy, &[]).unwrap();
    assert!(program.canonical().contains("$w"));
    let program = Program::compile(&text, Mode::Strategy, &[("w", ParamValue::Int(3))]).unwrap();
    assert!(program.canonical().contains("$w"));

    // A negative or integer value for a Number parameter keeps the parameter's type.
    let int = canonical(&expanded(&format!("{HEAD}band(px, Th=1) > 0")));
    let number = canonical(&expanded(&format!("{HEAD}band(px, Th=1.0) > 0")));
    assert_eq!(int, number);
    let negative = canonical(&expanded(&format!("{HEAD}band(px, Th=-1) > 0")));
    assert!(negative.contains("-(1.0)") || negative.contains("-1.0"));
    // A Bool parameter takes true or false (the checker, not the expander, judges the use).
    let flag = expanded(&format!("{HEAD}flag(px, On=false)"));
    assert!(flag.ends_with("& false)"), "{flag}");
}

#[test]
fn calls_nest_inside_other_expressions_and_repeat() {
    let source =
        format!("{HEAD}(rsi@1(px) + rsi@1(px, Period=5)) / rolling_mean(rsi@2(px), 3) > 0");
    let text = expanded(&source);
    assert!(Program::compile(&text, Mode::Strategy, &[]).is_ok());
    assert!(!text.contains("rsi"));
}

#[test]
fn inputs_bind_by_position_and_primary_must_match() {
    let source = "import primary jquants.equity.daily as px\nimport jquants.classification.sector33 as sec\nbasket(px, sec) > 0";
    let hand = "import primary jquants.equity.daily as px\nimport jquants.classification.sector33 as sec\ngroup_mean(px.close, sec) > 0";
    assert_eq!(canonical(&expanded(source)), canonical(hand));

    // A non-primary input of the Feature needs a non-primary alias of the caller.
    let mismatch = refused(&format!("{HEAD}market(px) > 0"));
    assert_eq!(mismatch.code, "DSL_FEATURE_PRIMARY_MISMATCH");
    let ok = "import primary jquants.equity.daily as px\nimport jquants.equity.daily as all\nmarket(all) < px.close";
    let hand = "import primary jquants.equity.daily as px\nimport jquants.equity.daily as all\nmean(all.close) < px.close";
    assert_eq!(canonical(&expanded(ok)), canonical(hand));

    let wrong = refused(&format!("{HEAD}rsi(sec) > 0"));
    assert_eq!(wrong.code, "DSL_UNKNOWN_NAME");
    let interface = refused(
        "import primary jquants.equity.daily as px\nimport jquants.classification.sector33 as sec\nrsi(sec) > 0",
    );
    assert_eq!(interface.code, "DSL_FEATURE_INPUT_MISMATCH");
}

#[test]
fn bad_calls_are_refused_where_they_are_written() {
    let at = |source: &str, code: &str| {
        let d = refused(source);
        assert_eq!(d.code, code, "{source}: {d:?}");
        d
    };
    at(&format!("{HEAD}rsi@9(px) > 0"), "DSL_FEATURE_NOT_FOUND");
    at(&format!("{HEAD}rsi@0(px) > 0"), "DSL_FEATURE_VERSION");
    at(&format!("{HEAD}rsi@1.5(px) > 0"), "DSL_FEATURE_VERSION");
    at(&format!("{HEAD}rsi(px, px) > 0"), "DSL_INVALID_ARGUMENTS");
    at(&format!("{HEAD}rsi() > 0"), "DSL_INVALID_ARGUMENTS");
    at(
        &format!("{HEAD}rsi(px, Nope=1) > 0"),
        "DSL_INVALID_ARGUMENTS",
    );
    at(
        &format!("{HEAD}rsi(px, Period=1, Period=2) > 0"),
        "DSL_DUPLICATE_ARGUMENT",
    );
    at(
        &format!("{HEAD}rsi(Period=1, px) > 0"),
        "DSL_ARGUMENT_ORDER",
    );
    at(
        &format!("{HEAD}rsi(px, Period=1.5) > 0"),
        "DSL_PARAMETER_TYPE",
    );
    at(
        &format!("{HEAD}rsi(px, Period=true) > 0"),
        "DSL_PARAMETER_TYPE",
    );
    at(
        &format!("{HEAD}rsi(px, Period=$nope) > 0"),
        "DSL_UNDECLARED_PARAMETER",
    );
    at(
        &format!("$x:1.5\n{HEAD}rsi(px, Period=$x) > 0"),
        "DSL_PARAMETER_TYPE",
    );
    at(
        &format!("{HEAD}rsi(px, Period=1+2) > 0"),
        "DSL_FEATURE_ARGUMENT",
    );
    at(
        &format!("{HEAD}rsi(px, rsi(px)) > 0"),
        "DSL_FEATURE_ARGUMENT",
    );
    let d = at(&format!("{HEAD}1 < rsi@9(px)"), "DSL_FEATURE_NOT_FOUND");
    assert_eq!(
        &format!("{HEAD}1 < rsi@9(px)")[d.span.start..d.span.end],
        "rsi@9(px)"
    );
}

#[test]
fn a_name_that_is_not_a_saved_feature_is_left_to_the_checker() {
    let source = format!("{HEAD}nothing(px) > 0");
    let out = expand(&source, Mode::Strategy, &library()).unwrap();
    assert!(!out.is_expanded());
    assert_eq!(out.text, source);
    let errors = Program::compile(&out.text, Mode::Strategy, &[]).unwrap_err();
    assert_eq!(errors[0].code, "DSL_UNKNOWN_FUNCTION");

    // Built-in functions are never looked up, and a source without calls is unchanged.
    let plain = format!("{HEAD}rolling_mean(px.close, 3) > 0");
    assert!(
        !expand(&plain, Mode::Strategy, &NoFeatures)
            .unwrap()
            .is_expanded()
    );
    // A header that does not read is the checker's to report.
    let broken = "import nothing\nrsi(px)";
    assert_eq!(
        expand(broken, Mode::Strategy, &library()).unwrap().text,
        broken
    );
}

#[test]
fn features_call_features_and_cycles_are_refused() {
    let nested = Library::new(&[
        (
            "inner",
            1,
            "$W:5\ninput primary s: equity_bar\nrolling_mean(s.close, $W)",
        ),
        (
            "outer",
            1,
            "input primary c: equity_bar\ninner(c, W=10) / inner(c)",
        ),
    ]);
    let out = expand(&format!("{HEAD}outer(px)"), Mode::Strategy, &nested).unwrap();
    let hand = format!("{HEAD}rolling_mean(px.close, 10) / rolling_mean(px.close, 5)");
    assert_eq!(
        Program::compile(&out.text, Mode::Strategy, &[])
            .unwrap()
            .canonical(),
        canonical(&hand)
    );

    let cyclic = Library::new(&[
        ("a", 1, "input primary s: equity_bar\nb(s)"),
        ("b", 1, "input primary s: equity_bar\na(s)"),
    ]);
    let d = expand(&format!("{HEAD}a(px)"), Mode::Strategy, &cyclic)
        .unwrap_err()
        .remove(0);
    assert_eq!(d.code, "DSL_FEATURE_CYCLE");
    let own = Library::new(&[("a", 1, "input primary s: equity_bar\na@1(s)")]);
    let d = expand(&format!("{HEAD}a(px)"), Mode::Strategy, &own)
        .unwrap_err()
        .remove(0);
    assert_eq!(d.code, "DSL_FEATURE_CYCLE");

    // A chain longer than the limit.
    let chain: Vec<(String, String)> = (0..12)
        .map(|i| {
            let body = if i == 11 {
                "s.close".to_owned()
            } else {
                format!("n{}(s)", i + 1)
            };
            (
                format!("n{i}"),
                format!("input primary s: equity_bar\n{body}"),
            )
        })
        .collect();
    let refs: Vec<(&str, u32, &str)> = chain
        .iter()
        .map(|(n, s)| (n.as_str(), 1, s.as_str()))
        .collect();
    let d = expand(
        &format!("{HEAD}n0(px)"),
        Mode::Strategy,
        &Library::new(&refs),
    )
    .unwrap_err()
    .remove(0);
    assert_eq!(d.code, "DSL_FEATURE_TOO_DEEP");
}

#[test]
fn a_called_feature_in_a_feature_source_and_two_ambiguous_names() {
    let source = "input primary c: equity_bar\nrsi@1(c) * 2";
    let out = expand(source, Mode::Feature, &library()).unwrap();
    assert!(Program::compile(&out.text, Mode::Feature, &[]).is_ok());

    let twice = Library(vec![
        FeatureSource {
            feature_id: "f1".into(),
            version: 1,
            name: "same".into(),
            source: "input primary s: equity_bar\ns.close".into(),
            snapshots: Vec::new(),
        },
        FeatureSource {
            feature_id: "f2".into(),
            version: 1,
            name: "same".into(),
            source: "input primary s: equity_bar\ns.open".into(),
            snapshots: Vec::new(),
        },
    ]);
    let d = expand(&format!("{HEAD}same(px)"), Mode::Strategy, &twice)
        .unwrap_err()
        .remove(0);
    assert_eq!(d.code, "DSL_FEATURE_AMBIGUOUS");
}

#[test]
fn diagnostics_of_the_expanded_text_are_located_at_the_call() {
    let source = format!("{HEAD}1 +  rsi@1(px, Period=0) > 0 & nothing > 2");
    let out = expand(&source, Mode::Strategy, &library()).unwrap();
    let errors = Program::compile(&out.text, Mode::Strategy, &[]).unwrap_err();
    // The window of 0 is inside the call; `nothing` is after it.
    let located: Vec<(String, String)> = errors
        .into_iter()
        .map(|d| {
            let d = out.locate(d);
            let text = source
                .chars()
                .skip(d.span.start)
                .take(d.span.end - d.span.start)
                .collect();
            (d.message, text)
        })
        .collect();
    assert!(
        located
            .iter()
            .any(|(m, t)| m.starts_with("`rsi@1` の中:") && t == "rsi@1(px, Period=0)"),
        "{located:?}"
    );
    assert!(located.iter().any(|(_, t)| t == "nothing"), "{located:?}");
    assert_eq!(out.calls.len(), 1);
    assert_eq!(out.calls[0].version, 1);
    let call = &out.calls[0];
    assert_eq!(
        call.span,
        Span::new(
            HEAD.chars().count() + 5,
            HEAD.chars().count() + 5 + "rsi@1(px, Period=0)".len()
        )
    );
}

#[test]
fn an_expanded_source_is_bounded() {
    let big = format!(
        "input primary s: equity_bar\n{}",
        ["s.close"; 2000].join(" + ")
    );
    let library = Library::new(&[("big", 1, &big)]);
    let call: Vec<String> = (0..4).map(|_| "big(px)".to_owned()).collect();
    let d = expand(
        &format!("{HEAD}{}", call.join(" + ")),
        Mode::Strategy,
        &library,
    )
    .unwrap_err()
    .remove(0);
    assert_eq!(d.code, "DSL_FEATURE_TOO_LARGE");
}
