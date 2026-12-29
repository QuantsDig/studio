//! A Strategy that names its instruments (`universe(code_in(1302, 1303))`, population.md
//! rule 4): its population is the named instruments alone, and a named instrument may be a
//! product other than an ordinary stock (an ETF).

mod common;

use common::*;

const ENTRY: &str = "digital_score(s.volume, 0, 5000)";
const NEVER: &str = "s.volume > 5000";
/// An ordinary stock beside [`A`], and two ETFs ([`B`] is one of them).
const STOCK: &str = "13040";
const ETF: &str = "13030";

fn world() -> World {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..w.sessions.len() {
        w.bar(A, k, 10.0, 10.0);
        w.bar(B, k, 20.0, 20.0);
        w.bar(ETF, k, 30.0, 30.0);
        w.bar(STOCK, k, 40.0, 40.0);
    }
    w.classify(A);
    w.classify_as(B, "014");
    w.classify_as(ETF, "014");
    w.classify(STOCK);
    w
}

fn bought(run: &Run) -> Vec<String> {
    let mut ids: Vec<String> = run
        .read()
        .fills()
        .unwrap()
        .into_iter()
        .map(|f| f.instrument_id)
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

fn strategy(clause: &str) -> qrp_strategy::Definition {
    let mut d = definition(ENTRY, NEVER, 0.5);
    d.declarations = format!("{IMPORT}{clause}");
    d
}

#[test]
fn the_named_instruments_are_the_population_whatever_their_product() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut request = request(s[0], s[s.len() - 1], "10000000");
    request.holding.max_positions = Some(4);
    // Nothing named: the ordinary stocks alone, as before.
    let all = run(&view, &strategy(""), &request);
    assert_eq!(bought(&all), ["JP_1301", "JP_1304"]);
    // Two ETFs named: they and nothing else.
    let etfs = run(&view, &strategy(" codes 1302,1303"), &request);
    assert_eq!(bought(&etfs), ["JP_1302", "JP_1303"]);
    // The order and a repeated code do not matter.
    let again = run(&view, &strategy(" codes 1303, 1302,1303"), &request);
    assert_eq!(bought(&again), bought(&etfs));
    // A stock and an ETF together; the other stock and the other ETF stay out.
    let mixed = run(&view, &strategy(" codes 1301,1302"), &request);
    assert_eq!(bought(&mixed), ["JP_1301", "JP_1302"]);
    // The other clauses still restrict the named ones (an AND): the ETFs are not Prime.
    let prime = run(&view, &strategy(" codes 1301,1302 markets 111"), &request);
    assert_eq!(bought(&prime), ["JP_1301"]);
    // A code that the data does not hold names nothing.
    let unknown = run(&view, &strategy(" codes 9999"), &request);
    assert!(bought(&unknown).is_empty());
}

#[test]
fn a_script_names_its_instruments_in_the_universe() {
    let script = "import primary jquants.equity.daily as s\nuniverse(code_in(1570, 1357, 130A))\nentry(s.close > 1)\nexit(s.close < 1)\n";
    let lowered = qrp_strategy::script::lower(script).unwrap();
    let definition = lowered.definition();
    assert!(
        definition.declarations.contains("codes 130A,1357,1570"),
        "{}",
        definition.declarations
    );
    let expanded = definition.expand(&qrp_dsl::expand::NoFeatures).unwrap();
    let checked = qrp_strategy::Strategy::check(&expanded.definition, &[]);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let restriction = checked.programs[0].1.restriction();
    assert_eq!(
        restriction.codes.codes().collect::<Vec<_>>(),
        ["130A", "1357", "1570"]
    );
    assert!(restriction.markets.is_all());
}

#[test]
fn a_code_in_that_is_not_codes_is_refused() {
    let script = |term: &str| {
        format!(
            "$code: 1570\nimport primary jquants.equity.daily as s\nuniverse({term})\nentry(s.close > 1)\nexit(s.close < 1)\n"
        )
    };
    let many: Vec<String> = (1000..1000 + qrp_dsl::CodeSet::MAX + 1)
        .map(|code| code.to_string())
        .collect();
    for term in [
        "code_in(157)".to_owned(),
        "code_in(15700)".to_owned(),
        "code_in(130a)".to_owned(),
        "code_in(1570), code_in(1357)".to_owned(),
        "code_in($code)".to_owned(),
        format!("code_in({})", many.join(",")),
    ] {
        let refused = qrp_strategy::script::lower(&script(&term)).unwrap_err();
        assert_eq!(refused.code, "STRATEGY_UNIVERSE_TERM", "{term}");
    }
}
