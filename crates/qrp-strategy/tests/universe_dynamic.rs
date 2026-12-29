//! A Strategy whose `universe(…)` holds conditions of the data (dsl.md §5): its candidates and
//! cross-sectional values are those of the instruments the conditions let in on each day.

mod common;

use common::*;

const ENTRY: &str = "digital_score(s.volume, 0, 5000)";
const NEVER: &str = "s.volume > 5000";
const C: &str = "13030";

fn world() -> World {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..w.sessions.len() {
        w.bar(A, k, 10.0, 10.0);
        w.bar(B, k, 20.0, 20.0);
        w.bar(C, k, 30.0, 30.0);
    }
    for code in [A, B, C] {
        w.classify_in(code, "0111");
    }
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

fn strategy(universe: &str) -> qrp_strategy::Definition {
    let mut d = definition(ENTRY, NEVER, 0.5);
    d.declarations = format!("{IMPORT}{universe}");
    d
}

#[test]
fn only_the_instruments_the_conditions_let_in_are_bought() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut request = request(s[0], s[s.len() - 1], "10000000");
    request.holding.max_positions = Some(3);
    let all = run(&view, &strategy(""), &request);
    assert_eq!(bought(&all), ["JP_1301", "JP_1302", "JP_1303"]);
    // A condition of each instrument.
    let high = run(&view, &strategy("\nuniverse s.close >= 20"), &request);
    assert_eq!(bought(&high), ["JP_1302", "JP_1303"]);
    // A cross-sectional condition: the top 2 closes of the day.
    let top = run(&view, &strategy("\nuniverse top_n(s.close, 2)"), &request);
    assert_eq!(bought(&top), ["JP_1302", "JP_1303"]);
    // The two stages: the top 1 among those with a close of 20 or more.
    let both = run(
        &view,
        &strategy("\nuniverse top_n(s.close, 1)\nuniverse s.close >= 20"),
        &request,
    );
    assert_eq!(bought(&both), ["JP_1303"]);
    // The population is part of the Strategy: the same population gives the same answer.
    let again = run(&view, &strategy("\nuniverse s.close >= 20"), &request);
    assert_eq!(bought(&again), bought(&high));
}

/// The days an instrument is outside the population are `NOT_QUALIFIED` decisions with the reason
/// `MARKET_NOT_SELECTED`, as with a market the Strategy does not name (`decisions.outcomes` counts the
/// outcome, `decisions.not_qualified` the reason).
#[test]
fn an_instrument_outside_the_population_is_not_qualified_for_the_market_reason() {
    let w = world();
    let s = w.sessions.clone();
    let days = s.len() as u64;
    let (_root, view) = w.open();
    let request = request(s[0], s[s.len() - 1], "10000000");
    let markets = run(&view, &strategy(" markets 112"), &request);
    assert_eq!(
        markets.summary.decisions.not_qualified["MARKET_NOT_SELECTED"],
        3 * days
    );
    // Instrument A (a close of 10) is outside the population on every day.
    let dynamic = run(&view, &strategy("\nuniverse s.close >= 20"), &request);
    assert_eq!(
        dynamic.summary.decisions.not_qualified["MARKET_NOT_SELECTED"],
        days
    );
    assert_eq!(dynamic.summary.decisions.outcomes["NOT_QUALIFIED"], days);
    let staged = run(
        &view,
        &strategy("\nuniverse top_n(s.close, 1)\nuniverse s.close >= 20"),
        &request,
    );
    assert_eq!(
        staged.summary.decisions.not_qualified["MARKET_NOT_SELECTED"],
        2 * days
    );
    assert_eq!(staged.summary.decisions.outcomes["NOT_QUALIFIED"], 2 * days);
}
