//! A signal that comes again while the position is held: `exit_return` counts every signal day
//! as a holding of its own, the Preview makes one round trip of them (qql.md 2.1 `exit_return`,
//! quantity-engine.md 4.1 and 4.9). And the stages after the first: `exit_return` has the first
//! stage (`exit1`) and no other, so a `position.stage` of 2 never comes.
//!
//! The world is one instrument with a volume of 2000 on the signal sessions only (the Entry and
//! the `where`), no split and no gap.

use qrp_data::{DataPlane, Date, View};
use qrp_dsl::Settings;
use qrp_engine::{AddBuy, BuyHold, Costs, Decimal, Sizing};
use qrp_strategy::{Definition, Holding, PreviewArea, PreviewRequest, Threshold, preview};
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

/// The held-position exit of the tests: sold at the open after 5 sessions held.
const EXIT: &str = "position.bars_held >= 5";

/// What the Preview did for these signal sessions: the reasons of the orders in order (each
/// with its direction) and the number of fills.
struct Done {
    orders: Vec<(String, String)>,
    fills: usize,
}

impl Done {
    fn count(&self, direction: &str, reason: &str) -> usize {
        self.orders
            .iter()
            .filter(|(d, r)| d == direction && r == reason)
            .count()
    }
}

fn preview_of(view: &View, sessions: &[Date], from: usize, holding: Holding) -> Done {
    let definition = Definition {
        chart_reads: Vec::new(),
        exit_held: Some(EXIT.into()),
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: IMPORT.into(),
        filter: None,
        entry: "linear_score(s.volume, 1000, 2000)".into(),
        exit: String::new(),
        exit1: None,
        entry_threshold: Threshold::Value(0.5),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    };
    let request = PreviewRequest {
        holding,
        from: sessions[from],
        to: *sessions.last().unwrap(),
        initial_cash: Decimal::from(1_000_000),
        costs: Costs {
            commission_rate: 0.0,
            slippage_bps: 0.0,
            withholding_tax: false,
        },
        settings: Settings {
            target_gross_budget_jpy: 10_000_000,
            minimum_purchasable_lots: 1,
        },
        sizing: Sizing::AtDecision(BuyHold::UpperLimit),
        provider: qrp_strategy::providers::Provider::Rate,
        record_volume: false,
    };
    let area = tempfile::tempdir().unwrap();
    preview(view, &definition, &[], &request, area.path(), |_| {
        std::ops::ControlFlow::Continue(())
    })
    .unwrap_or_else(|e| panic!("{e}"));
    let read = PreviewArea::open(area.path()).unwrap();
    Done {
        orders: read
            .orders()
            .unwrap()
            .into_iter()
            .map(|o| (o.direction, o.reason))
            .collect(),
        fills: read.fills().unwrap().len(),
    }
}

/// `exit_return` over the sessions of `from..=to` of the world (the rows of `where`), and its
/// count and the sum of the known returns.
fn measured(
    view: &mut View,
    sessions: &[Date],
    from: usize,
    to: usize,
    exit: &Value,
) -> (i64, f64) {
    let query = json!({
        "kind": "search",
        "period": {"from": sessions[from].to_string(), "to": sessions[to].to_string()},
        "where": "s.volume >= 2000",
        "exits": {"x": exit},
        "measure": {"r": "exit_return(x)"},
        "agg": {"n": "count()", "total": "sum(r)"},
    });
    let search = compile(&query).unwrap_or_else(|e| panic!("{e}"));
    let out = qrp_qql::run(view, None, &search).unwrap_or_else(|e| panic!("{e}"));
    let col = |name: &str| out.columns.iter().position(|c| c == name).unwrap();
    (
        out.rows[0][col("n")].as_i64().unwrap(),
        out.rows[0][col("total")].as_f64().unwrap_or(0.0),
    )
}

/// A signal that comes again while the position is held (sessions 10 and 12, the position of
/// the first sold after 5 sessions; a third signal on session 30 after the sale): `exit_return`
/// has one holding for each of the three days, the Preview two round trips. The Preview's
/// rule for the held instrument is `add_buy`: the default adds to the position (one position, one
/// sale), `forbid` and a holding limit do not buy again, `lots` adds a lot of its own (a sale
/// for each lot). The difference is the one written in qql.md (`exit_return`).
#[test]
fn a_signal_again_while_held_is_a_holding_of_its_own_for_exit_return_and_one_round_trip_for_the_preview()
 {
    let signals = [10, 12, 30];
    let (_root, mut view, sessions) = world(&signals);

    let rule = |add_buy: Option<AddBuy>, reserve_ratio: Option<f64>, max: Option<u32>| Holding {
        max_positions: max,
        add_buy,
        reserve_ratio,
        ..Holding::default()
    };
    // (the rule, the BUYs of a new instrument, the adds, the sales)
    let cases = [
        ("the default", rule(None, None, None), 2, 1, 2),
        ("forbid", rule(Some(AddBuy::Forbid), None, None), 2, 0, 2),
        (
            "merge with a reserve",
            rule(Some(AddBuy::Merge), Some(0.5), None),
            2,
            1,
            2,
        ),
        (
            "lots with a reserve",
            rule(Some(AddBuy::Lots), Some(0.5), None),
            2,
            1,
            3,
        ),
        ("a holding limit of 1", rule(None, None, Some(1)), 2, 0, 2),
    ];
    for (name, holding, new, adds, sales) in cases {
        let done = preview_of(&view, &sessions, 10, holding);
        assert_eq!(
            done.count("BUY", "ENTRY_NEW"),
            new,
            "{name}: {:?}",
            done.orders
        );
        assert_eq!(
            done.count("BUY", "ENTRY_ADD"),
            adds,
            "{name}: {:?}",
            done.orders
        );
        assert_eq!(
            done.count("SELL", "EXIT_ALL"),
            sales,
            "{name}: {:?}",
            done.orders
        );
        assert_eq!(done.fills, new + adds + sales, "{name}");
    }
    // The default and the rules that do not add have the same round trips: two (the position of
    // the signals 10 and 12 is one, the position of the signal 30 is the other).

    let exit = json!({"declarations": IMPORT, "exit_held": EXIT, "horizon": 60});
    let (n, total) = measured(&mut view, &sessions, 10, 30, &exit);
    assert_eq!(n, 3, "a holding for every signal day");
    // Each day is the holding it would be alone: the others change nothing of its return.
    let alone: f64 = signals
        .iter()
        .map(|&t| {
            let (one, r) = measured(&mut view, &sessions, t, t, &exit);
            assert_eq!(one, 1);
            r
        })
        .sum();
    assert!((total - alone).abs() < 1e-12, "{total} {alone}");
}

/// The stages after the first: `exit_return` has the first stage (`exit1`) and no other, so
/// `position.stage` is 0 until the first stage is sold and 1 after, and an exit that waits for
/// a stage of 2 never holds: the query is refused (`QQL_INVALID_QUERY`, since 旧番号 1689; before it,
/// the return was unknown at the horizon). A Strategy with stages given as `strategy` is refused
/// too (R57).
#[test]
fn a_stage_of_2_never_comes_in_exit_return() {
    let (_root, mut view, sessions) = world(&[10]);
    let query_of = |exit_held: &str| {
        json!({
            "kind": "search",
            "period": {"from": sessions[10].to_string(), "to": sessions[10].to_string()},
            "where": "s.volume >= 2000",
            "exits": {"x": {
                "declarations": IMPORT,
                "exit1": "s.close >= position.entry_price * 1.01",
                "exit_held": exit_held,
                "horizon": 40,
            }},
            "measure": {"r": "exit_return(x)"},
            "agg": {"n": "count()", "known": "known(r)"},
        })
    };
    // The sale after the first stage is a stage of 1: the return is known.
    let search = compile(&query_of("position.stage >= 1")).unwrap_or_else(|e| panic!("{e}"));
    let out = qrp_qql::run(&mut view, None, &search).unwrap_or_else(|e| panic!("{e}"));
    let col = |name: &str| out.columns.iter().position(|c| c == name).unwrap();
    assert_eq!(
        out.rows[0][col("known")].as_f64(),
        Some(1.0),
        "a stage of 1 comes"
    );
    // A stage of 2 does not come, and the query says so: it is refused (`dead_branch`, 旧番号 1689),
    // not run to an unknown return.
    let Err(refused) = compile(&query_of("position.stage >= 2")) else {
        panic!("a stage of 2 is refused")
    };
    assert_eq!(refused.code, "QQL_INVALID_QUERY", "{refused}");
    assert!(
        refused.message.contains("position.stage"),
        "the refusal names the condition: {refused}"
    );
}

/// The round trip of the Preview for one signal, bought as two lots (the lots of the measure),
/// from an exit with `exit1` and an `exit_held` of its own: the yen of the sales over the yen of
/// the purchase, minus 1; `None` when it is not sold out.
fn one_stage_preview(
    view: &View,
    sessions: &[Date],
    signal: usize,
    exit_held: &str,
    exit1: &str,
) -> Option<f64> {
    let definition = Definition {
        chart_reads: Vec::new(),
        exit_held: Some(exit_held.into()),
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: IMPORT.into(),
        filter: None,
        entry: "linear_score(s.volume, 1000, 2000)".into(),
        exit: String::new(),
        exit1: Some(exit1.into()),
        entry_threshold: Threshold::Value(0.5),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    };
    let (open, _, _) = prices(signal + 1);
    let request = PreviewRequest {
        holding: Holding::default(),
        from: sessions[signal],
        to: *sessions.last().unwrap(),
        initial_cash: Decimal::from((open * 250.0).round() as i64),
        costs: Costs {
            commission_rate: 0.0,
            slippage_bps: 0.0,
            withholding_tax: false,
        },
        settings: Settings {
            target_gross_budget_jpy: 10_000_000,
            minimum_purchasable_lots: 1,
        },
        sizing: Sizing::AtOpen,
        provider: qrp_strategy::providers::Provider::Rate,
        record_volume: false,
    };
    let area = tempfile::tempdir().unwrap();
    preview(view, &definition, &[], &request, area.path(), |_| {
        std::ops::ControlFlow::Continue(())
    })
    .unwrap_or_else(|e| panic!("{e}"));
    let read = PreviewArea::open(area.path()).unwrap();
    let fills = read.fills().unwrap();
    let orders = read.orders().unwrap();
    assert_eq!(fills[0].quantity, 200, "two lots bought");
    let cost = fills[0].quantity as f64 * fills[0].price + fills[0].cost;
    let mut proceeds = 0.0;
    for fill in &fills[1..] {
        let order = orders.iter().find(|o| o.order_id == fill.order_id).unwrap();
        proceeds += -fill.quantity as f64 * fill.price - fill.cost;
        if order.reason == "EXIT_ALL" {
            return Some(proceeds / cost - 1.0);
        }
    }
    None
}

/// An exit written in the query with a branch for a stage of 2 (a hand-made exit of three
/// stages): the branch never holds, and the value is the one of the Preview of the same text as
/// a Strategy of one stage, with no sign in the answer; the exit whose only way out is that
/// branch is unknown, with the state 4.
#[test]
fn a_branch_for_a_stage_of_2_is_refused_and_the_rest_is_the_one_stage_previews() {
    // The branch for a stage of 2 never holds: written in the exit it is refused (旧番号 1689).
    let with_the_branch = "position.stage == 1 & s.close < position.high_since_entry * 0.97 | position.stage >= 2 & s.close < position.entry_price | position.bars_held >= 25";
    let exit_held = "position.stage == 1 & s.close < position.high_since_entry * 0.97 | position.bars_held >= 25";
    let exit1 = "s.close >= position.entry_price * 1.01";
    {
        let (_root, _view, sessions) = world(&[10]);
        let query = json!({
            "kind": "search",
            "period": {"from": sessions[10].to_string(), "to": sessions[10].to_string()},
            "where": "s.volume >= 2000",
            "exits": {"x": {
                "declarations": IMPORT, "exit_held": with_the_branch, "exit1": exit1, "horizon": 60,
            }},
            "measure": {"r": "exit_return(x)"},
            "agg": {"n": "count()"},
        });
        let Err(refused) = compile(&query) else {
            panic!("the branch of a stage of 2 is refused")
        };
        assert_eq!(refused.code, "QQL_INVALID_QUERY", "{refused}");
    }
    let signals = [5, 10, 18, 22, 30, 35, 45];
    let mut known = 0;
    for &t in &signals {
        // One signal in the world: a second one would be a buy of the Preview's of its own.
        let (_root, mut view, sessions) = world(&[t]);
        let exit =
            json!({"declarations": IMPORT, "exit_held": exit_held, "exit1": exit1, "horizon": 60});
        let (n, got) = measured(&mut view, &sessions, t, t, &exit);
        assert_eq!(n, 1);
        match one_stage_preview(&view, &sessions, t, exit_held, exit1) {
            Some(expected) => {
                assert!(
                    (got - expected).abs() < 1e-12,
                    "signal {t}: {got} {expected}"
                );
                known += 1;
            }
            None => assert_eq!(got, 0.0, "signal {t}"),
        }
    }
    assert!(known >= 4, "{known}");

    // Only that branch: refused as well.
    let (_root, _view, sessions) = world(&[10]);
    let query = json!({
        "kind": "search",
        "period": {"from": sessions[10].to_string(), "to": sessions[10].to_string()},
        "where": "s.volume >= 2000",
        "exits": {"x": {
            "declarations": IMPORT, "exit1": exit1, "exit_held": "position.stage >= 2", "horizon": 40,
        }},
        "measure": {"r": "exit_return(x)", "st": "exit_state(x)"},
        "agg": {"n": "count()", "st": "mean(st)"},
    });
    let Err(refused) = compile(&query) else {
        panic!("a stage of 2 is refused")
    };
    assert_eq!(refused.code, "QQL_INVALID_QUERY", "{refused}");
}
