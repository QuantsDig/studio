//! The notes of `exit_return` against what the exit does, on generated exits (the hand-made
//! ones are `exit_notes.rs`). An exit `s.close < 0 | <term>` sells where the term holds and
//! nowhere else, so its answer is that of `s.close < 0` (never sells) exactly when no position
//! the follow holds ever meets the term: that is the oracle of a note.
//!
//! - A comparison the answer told (`bars_held`, `lots`, `entry_prices`) is one no position meets:
//!   the same answer as without it (a note changes no value, qql.md `exit_notes`).
//! - A comparison on `position.bars_held`, `position.lots` or the two entry prices that some
//!   position meets is not told (the answer differs from the one without it).
//!
//! The world has no split, so a term on the lots of the position is the lots bought.

use qrp_data::{DataPlane, Date, View};

use serde_json::{Value, json};
use tempfile::TempDir;

fn compile(query: &serde_json::Value) -> Result<qrp_qql::Search, qrp_qql::QqlError> {
    qrp_qql::compile(query, &qrp_dsl::expand::NoFeatures)
}

const CODE: &str = "13010";
const IMPORT: &str = "import primary jquants.equity.daily as s";

fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

/// Weekdays 2024-01-01..=2024-05-31.
fn calendar() -> Vec<(Date, u8)> {
    let mut calendar = Vec::new();
    let mut d = day("2024-01-01");
    while d <= day("2024-05-31") {
        calendar.push((d, u8::from((d.0 + 3).rem_euclid(7) < 5)));
        d = d.next();
    }
    calendar
}

/// The open, high and close of session `t`: a rise, so that the cash of the first purchase is
/// not worth more lots later.
fn prices(t: usize) -> (f64, f64, f64) {
    let x = t as f64;
    let close = 1000.0 + (x * 0.41).sin() * 20.0 + x * 3.0;
    let open = close + (x * 0.77).sin() * 5.0;
    let high = open.max(close) + 6.0;
    (open, high, close)
}

/// The Data Plane of the one instrument, whose volume is 2000 on the sessions `signals` only.
fn world(signals: &[usize]) -> (TempDir, View, Vec<Date>) {
    let calendar = calendar();
    let sessions: Vec<Date> = calendar
        .iter()
        .filter(|(_, d)| *d == 1)
        .map(|(d, _)| *d)
        .collect();
    let mut bars = Vec::new();
    let mut master = Vec::new();
    for (t, session) in sessions.iter().enumerate() {
        master.push(json!({
            "Date": session.to_string(), "Code": CODE, "CoName": "x",
            "S33": "0050", "S33Nm": "x", "Mkt": "0111", "ProdCat": "011",
        }));
        let (open, high, close) = prices(t);
        bars.push(json!({
            "Date": session.to_string(), "Code": CODE,
            "O": open, "H": high, "L": open.min(close) - 3.0, "C": close,
            "Vo": if signals.contains(&t) { 2000.0 } else { 1000.0 },
            "AdjFactor": 1.0,
        }));
    }
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let rows: Vec<Value> = calendar
        .iter()
        .map(|(d, div)| json!({"Date": d.to_string(), "HolDiv": div.to_string()}))
        .collect();
    ingest
        .add_calendar(
            json!({ "data": rows }).to_string().as_bytes(),
            calendar[0].0,
            calendar[calendar.len() - 1].0,
        )
        .unwrap();
    ingest
        .add_daily_bars(json!({ "data": bars }).to_string().as_bytes())
        .unwrap();
    ingest
        .add_master(json!({ "data": master }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    (root, view, sessions)
}

const EXIT1: &str = "s.close >= position.entry_price * 1.02";

fn exit_query(
    exit_held: &str,
    exit1: Option<&str>,
    lots: Option<u64>,
    horizon: u64,
    declarations: &str,
) -> Value {
    let mut exit =
        json!({"declarations": declarations, "exit_held": exit_held, "horizon": horizon});
    if let Some(exit1) = exit1 {
        exit["exit1"] = json!(exit1);
    }
    if let Some(lots) = lots {
        exit["lots"] = json!(lots);
    }
    json!({
        "kind": "search",
        "period": {"from": "2024-01-02", "to": "2024-01-31"},
        "where": "s.volume >= 2000",
        "exits": {"x": exit},
        "measure": {"r": "exit_return(x)", "st": "exit_state(x)"},
        "agg": {"n": "count()", "r": "mean(r)", "st": "mean(st)"},
    })
}

fn answer(view: &mut View, query: &Value) -> serde_json::Value {
    let search = compile(query).unwrap_or_else(|e| panic!("{} {}", e.code, e.message));
    let output = qrp_qql::run(view, None, &search).unwrap_or_else(|e| panic!("{e}"));
    serde_json::to_value(&output).unwrap()
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

const COMPARES: [&str; 6] = [">=", ">", "==", "<", "<=", "!="];

/// A comparison on one of the three kinds of terms the notes know.
fn term(r: &mut Rng, horizon: u64, lots: u64) -> String {
    let cmp = COMPARES[r.below(COMPARES.len())];
    match r.below(3) {
        0 => format!("position.bars_held {cmp} {}", r.below(horizon as usize + 3)),
        1 => format!("position.lots {cmp} {}", r.below(lots as usize + 3)),
        _ => format!("position.entry_price {cmp} position.first_entry_price"),
    }
}

fn kinds(answer: &Value) -> Vec<String> {
    answer
        .get("exit_notes")
        .and_then(Value::as_array)
        .map(|notes| {
            notes
                .iter()
                .filter_map(|n| n["kind"].as_str())
                .filter(|k| ["bars_held", "lots", "entry_prices"].contains(k))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The answer of `base | <terms>` and the kinds of the notes it told.
fn ask(
    view: &mut View,
    terms: &[&str],
    exit1: Option<&str>,
    lots: u64,
    horizon: u64,
) -> (Value, Vec<String>) {
    let mut text = "s.close < 0".to_owned();
    for t in terms {
        text.push_str(&format!(" | ({t})"));
    }
    let a = answer(view, &exit_query(&text, exit1, Some(lots), horizon, IMPORT));
    let kinds = kinds(&a);
    (a, kinds)
}

#[test]
fn a_term_told_is_never_met_and_a_term_met_is_not_told() {
    let env = |name: &str, default: u64| -> u64 {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (seed, count) = (env("NOTES_SEED", 1), env("NOTES_N", 150) as usize);
    let mut r = Rng(0x9E37_79B9_7F4A_7C15 ^ seed.wrapping_mul(0x2545_F491_4F6C_DD1D));
    let (_root, mut view, _) = world(&[3, 5, 8, 12, 14, 19, 22]);
    let (mut told, mut met) = (0, 0);
    for n in 0..count {
        let horizon = [3u64, 5, 8, 10][r.below(4)];
        let lots = [1u64, 2, 3, 4][r.below(4)];
        let exit1 = [None, Some(EXIT1)][r.below(2)];
        let label = |terms: &[&str]| {
            format!(
                "case {n} (seed {seed}): {terms:?}, horizon {horizon}, lots {lots}, exit1 {}",
                exit1.is_some()
            )
        };
        // Two `|` branches: a told one changes nothing, so the answer is that of the exit
        // without the told ones; one met is not told.
        let a = term(&mut r, horizon, lots);
        let mut b = term(&mut r, horizon, lots);
        // The same condition twice is told once.
        while b == a {
            b = term(&mut r, horizon, lots);
        }
        let (base, _) = ask(&mut view, &[], exit1, lots, horizon);
        let (alone_a, kinds_a) = ask(&mut view, &[&a], exit1, lots, horizon);
        let (alone_b, kinds_b) = ask(&mut view, &[&b], exit1, lots, horizon);
        let (both, kinds_both) = ask(&mut view, &[&a, &b], exit1, lots, horizon);
        for (text, alone, kinds) in [(&a, &alone_a, &kinds_a), (&b, &alone_b, &kinds_b)] {
            let same = alone["rows"] == base["rows"];
            // After exit1 sells half, the lots are fewer only where the data makes exit1 sell:
            // a term on them is met by no position of this world, and is not a dead branch.
            let data_dependent = exit1.is_some() && text.contains("position.lots");
            if kinds.is_empty() && data_dependent {
                continue;
            }
            if kinds.is_empty() {
                met += 1;
                assert!(
                    !same,
                    "{}: `{text}` is not told, and the answer is the one without it (a dead branch nobody told): {alone}",
                    label(&[text])
                );
            } else {
                told += 1;
                assert!(
                    same,
                    "{}: `{text}` is told {kinds:?}, and the answer changed: {alone} {base}",
                    label(&[text])
                );
            }
        }
        // Together: the same notes as apart, and the answer of the branches that are met.
        assert_eq!(
            kinds_both.len(),
            kinds_a.len() + kinds_b.len(),
            "{}: {both}",
            label(&[&a, &b])
        );
        let live: Vec<&str> = [(&a, &kinds_a), (&b, &kinds_b)]
            .into_iter()
            .filter(|(_, k)| k.is_empty())
            .map(|(t, _)| t.as_str())
            .collect();
        let (expected, _) = ask(&mut view, &live, exit1, lots, horizon);
        assert_eq!(both["rows"], expected["rows"], "{}", label(&[&a, &b]));
    }
    println!("EXIT_NOTES|cases {count}, told {told}, not told {met}");
    assert!(told > 0 && met > 0, "the generator reaches both sides");
}

/// A world with a 1:`factor` consolidation on session `at`: the prices are `factor` times higher
/// from there.
fn consolidated_world(signals: &[usize], at: usize, factor: f64) -> (TempDir, View) {
    let calendar = calendar();
    let sessions: Vec<Date> = calendar
        .iter()
        .filter(|(_, d)| *d == 1)
        .map(|(d, _)| *d)
        .collect();
    let (mut bars, mut master) = (Vec::new(), Vec::new());
    for (t, session) in sessions.iter().enumerate() {
        master.push(json!({
            "Date": session.to_string(), "Code": CODE, "CoName": "x",
            "S33": "0050", "S33Nm": "x", "Mkt": "0111", "ProdCat": "011",
        }));
        let (open, high, close) = prices(t);
        let k = if t >= at { factor } else { 1.0 };
        bars.push(json!({
            "Date": session.to_string(), "Code": CODE,
            "O": open * k, "H": high * k, "L": (open.min(close) - 3.0) * k, "C": close * k,
            "Vo": if signals.contains(&t) { 2000.0 } else { 1000.0 },
            "AdjFactor": if t == at { factor } else { 1.0 },
        }));
    }
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let rows: Vec<Value> = calendar
        .iter()
        .map(|(d, div)| json!({"Date": d.to_string(), "HolDiv": div.to_string()}))
        .collect();
    ingest
        .add_calendar(
            json!({ "data": rows }).to_string().as_bytes(),
            calendar[0].0,
            calendar[calendar.len() - 1].0,
        )
        .unwrap();
    ingest
        .add_daily_bars(json!({ "data": bars }).to_string().as_bytes())
        .unwrap();
    ingest
        .add_master(json!({ "data": master }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    (root, view)
}

/// The rows an exit leaves without a value for a reason of the Strategy's rules are counted in
/// the notes (`left_rows`) as the `exit_state` of the rows says: 8 (the exit holds on the
/// decision day), 9 (it cannot be decided) and 10 (a conversion leaves no share).
#[test]
fn the_rows_the_notes_count_are_the_rows_of_that_exit_state() {
    let signals = [3, 6, 9, 12, 15, 18, 21, 24, 26, 27, 28, 29, 30, 31, 34];
    let held = "position.bars_held >= 6";
    // (the market exit, the exit of the held position, the note's kind, its state)
    let exits: [(Option<&str>, &str, &str, u32); 6] = [
        (None, held, "closed_by_conversion", 10),
        (Some("s.volume > 1500"), held, "exit_at_decision", 8),
        (Some("s.close > 0"), held, "exit_at_decision", 8),
        (
            Some("1 / (s.volume - 2000) > 0.5"),
            held,
            "exit_unknown_at_decision",
            9,
        ),
        (Some("s.volume < 0"), held, "closed_by_conversion", 10),
        (None, "position.bars_held >= 2", "closed_by_conversion", 10),
    ];
    for (factor, at) in [(500.0, 30usize), (1000.0, 27)] {
        let (_root, mut view) = consolidated_world(&signals, at, factor);
        for (market, exit_held, kind, state) in exits {
            let mut query = exit_query(exit_held, None, Some(2), 10, IMPORT);
            if let Some(market) = market {
                query["exits"]["x"]["exit"] = json!(market);
            }
            query["period"] = json!({"from": "2024-01-02", "to": "2024-03-29"});
            query["agg"] = json!({"n": "count()", "k": format!("mean(st == {state})")});
            let found = answer(&mut view, &query);
            let (n, k) = (
                found["rows"][0][0].as_f64().unwrap(),
                found["rows"][0][1].as_f64().unwrap(),
            );
            let rows = (n * k).round();
            let told: f64 = found["exit_notes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|n| n["kind"] == kind)
                .map(|n| n["rows"].as_f64().unwrap_or(0.0))
                .sum();
            assert_eq!(
                rows, told,
                "1:{factor} on session {at}, `{market:?} | {exit_held}`: {rows} rows are of state {state}, the notes say {told} ({kind}): {found}"
            );
            assert!(rows > 0.0, "the case reaches state {state}: {found}");
            println!("EXIT_NOTES|state {state} {market:?} {exit_held} 1:{factor}: {rows} rows");
        }
    }
}
