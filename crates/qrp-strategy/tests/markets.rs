//! A Strategy whose primary import names market divisions (`markets 111`, dsl.md §5): its
//! universe, candidates and cross-sectional values are those markets' only.

mod common;

use common::*;

const ENTRY: &str = "digital_score(s.volume, 0, 5000)";
const NEVER: &str = "s.volume > 5000";

fn world() -> World {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..w.sessions.len() {
        w.bar(A, k, 10.0, 10.0);
        w.bar(B, k, 20.0, 20.0);
    }
    // A is Prime, B is Growth.
    w.classify_in(A, "0111");
    w.classify_in(B, "0113");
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

fn strategy(markets: &str) -> qrp_strategy::Definition {
    let mut d = definition(ENTRY, NEVER, 0.5);
    d.declarations = format!("{IMPORT}{markets}");
    d
}

#[test]
fn only_the_chosen_markets_are_bought() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut request = request(s[0], s[s.len() - 1], "10000000");
    request.holding.max_positions = Some(2);
    let all = run(&view, &strategy(""), &request);
    assert_eq!(bought(&all), ["JP_1301", "JP_1302"]);
    let prime = run(&view, &strategy(" markets 111"), &request);
    assert_eq!(bought(&prime), ["JP_1301"]);
    let growth = run(&view, &strategy(" markets 113"), &request);
    assert_eq!(bought(&growth), ["JP_1302"]);
    // All three markets are the unrestricted import.
    let three = run(&view, &strategy(" markets 113,111,112"), &request);
    assert_eq!(bought(&three), bought(&all));
}

/// A script (as the editor's analysis lowers it) checks with the clause, also with the
/// constant Entry a definition without a Signal gets (the alias is the word after `as`).
#[test]
fn a_script_with_markets_checks() {
    for markets in [
        "",
        "universe(market_in(111))\n",
        "universe(market_in(111,112))\n",
        "universe(market_in(113))\n",
    ] {
        let script = format!(
            "import primary jquants.equity.daily as s\n{markets}entry(s.close > 1)\nexit(s.close < 1)\n"
        );
        let lowered = qrp_strategy::script::lower(&script).unwrap();
        let definition = lowered.definition();
        let expanded = definition.expand(&qrp_dsl::expand::NoFeatures).unwrap();
        let checked = qrp_strategy::Strategy::check(&expanded.definition, &[]);
        assert!(
            checked.diagnostics.is_empty(),
            "{markets:?}: {:?}",
            checked.diagnostics
        );
        // Every role's program carries the restriction.
        let codes = checked.programs[0].1.restriction().markets.codes();
        assert_eq!(
            codes,
            match markets {
                "universe(market_in(111))\n" => vec![111],
                "universe(market_in(111,112))\n" => vec![111, 112],
                "universe(market_in(113))\n" => vec![113],
                _ => vec![111, 112, 113],
            }
        );
    }
}

/// The market is chosen by a Bool parameter in a dynamic `universe` term (a Bool parameter is a
/// constant Condition): the same stocks are bought as with the clause `markets 113` when the
/// parameter is off, and as with no clause when it is on.
#[test]
fn a_bool_parameter_chooses_the_market_in_a_dynamic_universe_term() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut request = request(s[0], s[s.len() - 1], "10000000");
    request.holding.max_positions = Some(2);
    let dynamic = |all: bool| {
        let mut d = definition(ENTRY, NEVER, 0.5);
        d.declarations = format!("$all: false\n{IMPORT}\nuniverse $all | s.market_code == 113");
        run_with(
            &view,
            &d,
            &[("all", qrp_dsl::ParamValue::Bool(all))],
            &request,
        )
    };
    let everything = bought(&run(&view, &strategy(""), &request));
    let growth = bought(&run(&view, &strategy(" markets 113"), &request));
    assert_eq!(bought(&dynamic(false)), growth);
    assert_eq!(bought(&dynamic(true)), everything);
    assert_eq!(growth, ["JP_1302"]);
}

/// `market_in($m)`, `price_min($p)` and `price_max($p)` in `universe(…)` take parameters: they
/// are lowered to the conditions they stand for, and each run reads its own values.
#[test]
fn the_static_universe_terms_take_parameters() {
    use qrp_dsl::ParamValue::{Int, Number};
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut request = request(s[0], s[s.len() - 1], "10000000");
    request.holding.max_positions = Some(2);
    let script = "$m: 113\n$lo: 1.0\n$hi: 100.0\nimport primary jquants.equity.daily as s\nuniverse(market_in($m), price_min($lo), price_max($hi))\nentry(s.close > 1)\nexit(s.close < 1)\n";
    let lowered = qrp_strategy::script::lower(script).unwrap();
    assert!(
        lowered
            .declarations
            .contains("universe (s.market_code == $m)"),
        "{}",
        lowered.declarations
    );
    assert!(lowered.declarations.contains("universe (s.close >= $lo)"));
    let mut d = definition(ENTRY, NEVER, 0.5);
    d.declarations = lowered.declarations.clone();
    let go = |m: i64, lo: f64, hi: f64| {
        bought(&run_with(
            &view,
            &d,
            &[("m", Int(m)), ("lo", Number(lo)), ("hi", Number(hi))],
            &request,
        ))
    };
    assert_eq!(go(113, 1.0, 100.0), ["JP_1302"]);
    assert_eq!(go(111, 1.0, 100.0), ["JP_1301"]);
    // A price band that leaves the stock out (A is 10 yen, B is 20 yen).
    assert_eq!(go(113, 1.0, 15.0), Vec::<String>::new());
    assert_eq!(go(111, 11.0, 100.0), Vec::<String>::new());
    // The same as the clauses, with the literals.
    let literal = |terms: &str| {
        let script = format!(
            "import primary jquants.equity.daily as s\nuniverse({terms})\nentry(s.close > 1)\nexit(s.close < 1)\n"
        );
        let mut d = definition(ENTRY, NEVER, 0.5);
        d.declarations = qrp_strategy::script::lower(&script).unwrap().declarations;
        bought(&run(&view, &d, &request))
    };
    assert_eq!(
        literal("market_in(113), price_max(100)"),
        go(113, 1.0, 100.0)
    );
    assert_eq!(literal("market_in(111), price_max(15)"), go(111, 1.0, 15.0));
    // A term is written once, with a literal or with a parameter; only three terms take one.
    for bad in [
        "market_in(111), market_in($m)",
        "price_max(5), price_max($hi)",
        "sector_in($m)",
        "market_in(114, $m)",
        "price_min($lo, $hi)",
        "price_min($)",
    ] {
        let script = format!(
            "$m: 113\n$lo: 1.0\n$hi: 100.0\nimport primary jquants.equity.daily as s\nuniverse({bad})\nentry(s.close > 1)\nexit(s.close < 1)\n"
        );
        let error = qrp_strategy::script::lower(&script).unwrap_err();
        assert_eq!(error.code, "STRATEGY_UNIVERSE_TERM", "{bad}");
    }
}
