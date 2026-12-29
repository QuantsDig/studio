//! `exit_return` against the Preview: for one instrument bought on one decision day, the
//! return of the measure is the one of the Preview's fills (the yen of the sales over the
//! yen of the purchase), for exits that read the held position (an exit1, a snapshot, the
//! highest high, the bars held) and one that does not, across a 1:2 split and a gap in the
//! rows.

#[path = "../../qrp-strategy/tests/common/exprgen.rs"]
mod exprgen;

use qrp_data::{DataPlane, Date, View};
use qrp_dsl::Settings;
use qrp_engine::{Costs, Decimal, Sizing};
use qrp_strategy::{Definition, PreviewArea, PreviewRequest, Threshold, preview};
use serde_json::{Value, json};
use tempfile::TempDir;

/// A search with no saved Features to call.
fn compile(query: &serde_json::Value) -> Result<qrp_qql::Search, qrp_qql::QqlError> {
    qrp_qql::compile(query, &qrp_dsl::expand::NoFeatures)
}

const CODE: &str = "13010";
/// An instrument with a row on every session, never bought (the market has a price on the
/// sessions of the gap).
const OTHER: &str = "13020";
const IMPORT: &str = "import primary jquants.equity.daily as s";

/// The session of the 1:2 split, and the sessions without a row.
const SPLIT: usize = 40;
const GAP: [usize; 2] = [25, 26];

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

/// The unadjusted open, high and close of session `t` (halved from the split on).
fn prices(t: usize) -> (f64, f64, f64) {
    let x = t as f64;
    let close = 1000.0 + (x * 0.41).sin() * 60.0 + (x * 0.13).cos() * 35.0 + x * 1.5;
    let open = close + (x * 0.77).sin() * 12.0;
    let high = open.max(close) + 4.0 + (x * 0.29).cos().abs() * 9.0;
    let scale = if t >= SPLIT { 0.5 } else { 1.0 };
    (open * scale, high * scale, close * scale)
}

/// The Data Plane of the one instrument, whose volume is 2000 on session `signal` only
/// (the Entry and the `where` of the tests), and its sessions.
fn world(signal: usize) -> (TempDir, View, Vec<Date>) {
    world_with(signal, None)
}

/// [`world`], and with `halt`: the session the exchange stopped all trading on (known-limits
/// K37): no instrument has a row, nor a master row, but the calendar has the session and the
/// sessions after it have rows.
fn world_with(signal: usize, halt: Option<usize>) -> (TempDir, View, Vec<Date>) {
    world_signals(&[signal], halt)
}

/// [`world_with`], whose volume is 2000 on every session of `signals` (the Entry fires again
/// on the later ones, while the first purchase is held).
fn world_signals(signals: &[usize], halt: Option<usize>) -> (TempDir, View, Vec<Date>) {
    let calendar = calendar();
    let sessions: Vec<Date> = calendar
        .iter()
        .filter(|(_, d)| *d == 1)
        .map(|(d, _)| *d)
        .collect();
    let mut bars = Vec::new();
    let mut master = Vec::new();
    for (t, session) in sessions.iter().enumerate() {
        if halt == Some(t) {
            continue;
        }
        for code in [CODE, OTHER] {
            master.push(json!({
                "Date": session.to_string(), "Code": code, "CoName": "x",
                "S33": "0050", "S33Nm": "x", "Mkt": "0111", "ProdCat": "011",
            }));
        }
        bars.push(json!({
            "Date": session.to_string(), "Code": OTHER,
            "O": 500.0, "H": 510.0, "L": 490.0, "C": 505.0, "Vo": 1000.0, "AdjFactor": 1.0,
        }));
        if GAP.contains(&t) {
            continue;
        }
        let (open, high, close) = prices(t);
        bars.push(json!({
            "Date": session.to_string(), "Code": CODE,
            "O": open, "H": high, "L": open.min(close) - 3.0, "C": close,
            "Vo": if signals.contains(&t) { 2000.0 } else { 1000.0 },
            "AdjFactor": if t == SPLIT { 0.5 } else { 1.0 },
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

struct Exit {
    snapshots: &'static str,
    exit: &'static str,
    exit1: Option<&'static str>,
}

const EXITS: [Exit; 8] = [
    // Two stages: half at +4% of the entry, the rest 3% under the highest high, at the
    // snapshot stop or after 15 sessions.
    Exit {
        snapshots: "snapshot stop = s.close * 0.95",
        exit: "position.stage == 1 & s.close < position.high_since_entry * 0.97 | s.close < position.snap.stop | position.bars_held >= 15",
        exit1: Some("s.close >= position.entry_price * 1.04"),
    },
    // A stop on the adjusted series, kept as a ratio (not restated by the split).
    Exit {
        snapshots: "snapshot mid = rolling_mean(s.adj_close, 5)",
        exit: "s.adj_close < position.snap.mid * 0.97 | position.bars_held >= 12",
        exit1: None,
    },
    // No position: the close under its 5-session mean.
    Exit {
        snapshots: "",
        exit: "s.close < rolling_mean(s.close, 5)",
        exit1: None,
    },
    // The close near the lowest low since the entry (restated by the split).
    Exit {
        snapshots: "",
        exit: "s.close < position.low_since_entry * 1.004 | position.bars_held >= 12",
        exit1: None,
    },
    // 3% under the highest close since the entry (restated by the split).
    Exit {
        snapshots: "",
        exit: "s.close < position.close_high_since_entry * 0.97 | position.bars_held >= 12",
        exit1: None,
    },
    // A track of the highest close (a price per share, restated by the split).
    Exit {
        snapshots: "track ceiling = max(s.close)",
        exit: "s.close < position.track.ceiling * 0.97 | position.bars_held >= 15",
        exit1: None,
    },
    // A track that starts after a breakout of the decision day's 5-session high and keeps
    // the highest 5-session low (a split-adjusted ratio of the day's close would not be
    // restated, a price is).
    Exit {
        snapshots: "snapshot line = rolling_max(s.high, 5)\ntrack floor = max(rolling_min(s.low, 5)) when position.close_high_since_entry > position.snap.line",
        exit: "is_known(position.track.floor) & s.close < position.track.floor | position.bars_held >= 15",
        exit1: None,
    },
    // `max` / `min` of two values, with the position and with a track of the largest true
    // range (`max(max(a, b))`: the aggregation of the two-operand function).
    Exit {
        snapshots: "track range = max(max(s.high - s.low, abs(s.high - lag(s.close, 1))))",
        exit: "s.close < max(position.entry_price * 0.97, position.high_since_entry - 2 * position.track.range) | position.bars_held >= 15",
        exit1: None,
    },
];

enum Bought {
    Not,
    /// The return of the round trip, `None` when it is still held at the end.
    Return(Option<f64>),
}

/// The Preview's one round trip from the decision on `signal` (two lots bought), with the
/// costs (commission rate, slippage in bps).
fn preview_return(
    view: &View,
    sessions: &[Date],
    signal: usize,
    exit: &Exit,
    (commission_rate, slippage_bps): (f64, f64),
    lots: u64,
) -> Bought {
    let definition = Definition {
        chart_reads: Vec::new(),
        exit_held: Some(exit.exit.into()),
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: format!("{IMPORT}\n{}", exit.snapshots),
        filter: None,
        entry: "linear_score(s.volume, 1000, 2000)".into(),
        exit: String::new(),
        exit1: exit.exit1.map(str::to_owned),
        entry_threshold: Threshold::Value(0.5),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    };
    // `lots` lots (of 100 shares) at the fill's open, sized at the open: the cash buys them
    // and not the next one (half a lot over).
    let (open, _, _) = prices(signal + 1);
    let cash = (open
        * (lots as f64 * 100.0 + 50.0)
        * (1.0 + slippage_bps / 10_000.0)
        * (1.0 + commission_rate))
        .round()
        .to_string();
    let request = PreviewRequest {
        holding: Default::default(),
        from: sessions[signal],
        to: *sessions.last().unwrap(),
        initial_cash: cash.parse::<Decimal>().unwrap(),
        costs: Costs {
            commission_rate,
            slippage_bps,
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
    let summary = preview(view, &definition, &[], &request, area.path(), |_| {
        std::ops::ControlFlow::Continue(())
    })
    .unwrap_or_else(|e| panic!("{e}"));

    let read = PreviewArea::open(area.path()).unwrap();
    let fills = read.fills().unwrap();
    if fills.is_empty() && summary.decisions.buys.no_open_price == 1 {
        // No open on the fill's session: the BUY expired, and the measure is unknown.
        return Bought::Return(None);
    }
    if fills.is_empty() {
        // The Preview does not buy when the Exit holds on the decision day (an Exit that
        // does not read the position); the measure buys every row of `where`.
        assert!(
            summary.decisions.buys.signals == 0,
            "signal {signal}: {:?}",
            summary.decisions
        );
        return Bought::Not;
    }
    let orders = read.orders().unwrap();
    let (bought, cost) = (
        fills[0].quantity,
        fills[0].quantity as f64 * fills[0].price + fills[0].cost,
    );
    assert_eq!(bought, lots as i64 * 100, "{lots} lots bought");
    let mut proceeds = 0.0;
    for fill in &fills[1..] {
        let order = orders.iter().find(|o| o.order_id == fill.order_id).unwrap();
        if order.direction == "BUY" {
            break;
        }
        proceeds += -fill.quantity as f64 * fill.price - fill.cost;
        if order.reason == "EXIT_ALL" {
            return Bought::Return(Some(proceeds / cost - 1.0));
        }
    }
    Bought::Return(None)
}

fn measure(
    view: &mut View,
    sessions: &[Date],
    signal: usize,
    exit: &Exit,
    costs: Option<(f64, f64)>,
    lots: u64,
) -> Option<f64> {
    let declarations = if exit.snapshots.is_empty() {
        IMPORT.to_owned()
    } else {
        format!("{IMPORT}\n{}", exit.snapshots)
    };
    let mut x = json!({
        "declarations": declarations, "exit_held": exit.exit, "exit1": exit.exit1, "horizon": 60,
        "lots": lots,
    });
    if let Some((commission, slippage)) = costs {
        x["commission_rate"] = json!(commission);
        x["slippage_bps"] = json!(slippage);
    }
    let query = json!({
        "kind": "search",
        "period": {"from": sessions[signal].to_string(), "to": sessions[signal].to_string()},
        "where": "s.volume >= 2000",
        "exits": {"x": x},
        "measure": {"r": "exit_return(x)"},
        "agg": {"n": "count()", "r": "mean(r)"},
    });
    let search = compile(&query).unwrap_or_else(|e| panic!("{e}"));
    let out = run(view, None, &search).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(out.columns, ["n", "r"]);
    assert_eq!(out.rows[0][0], json!(1));
    out.rows[0][1].as_f64()
}

/// A search whose `inputs` restrict the markets evaluates its exits (declared by default
/// under the same restriction) with its roots: the same rows as the unrestricted search for
/// a market the instrument is in, none for another.
#[test]
fn exits_follow_the_searchs_markets() {
    let (_root, mut view, sessions) = world(10);
    let query = |markets: &str| {
        json!({
            "kind": "search",
            "period": {"from": sessions[10].to_string(), "to": sessions[10].to_string()},
            "inputs": format!("input primary s: equity_bar{markets}"),
            "where": "s.volume >= 2000",
            "exits": {"x": {"exit_held": "s.close < position.entry_price * 0.97", "horizon": 20}},
            "measure": {"r": "exit_return(x)"},
            "agg": {"n": "count()", "r": "mean(r)"},
        })
    };
    let go = |view: &mut View, markets: &str| {
        let search = compile(&query(markets)).unwrap_or_else(|e| panic!("{e}"));
        run(view, None, &search).unwrap_or_else(|e| panic!("{markets}: {e}"))
    };
    let all = go(&mut view, "");
    let prime = go(&mut view, " markets 111");
    assert_eq!(prime.rows, all.rows);
    assert_eq!(all.rows[0][0], json!(1));
    let growth = go(&mut view, " markets 113");
    assert_eq!(growth.rows.len(), 0, "{:?}", growth.rows);
}

#[test]
fn exit_return_is_the_previews_round_trip() {
    round_trips(None);
}

/// A session nobody traded on (K37), between the decision and the sale: a sale decided the
/// session before is not carried over it by the Preview, which decides again from the next
/// session's close. The measure's round trip is the Preview's, whichever session the halt
/// falls on.
#[test]
fn exit_return_over_a_session_nobody_traded_on_is_the_previews_round_trip() {
    round_trips_over_a_halt(None, &[5, 10, 18, 22], 2..18);
}

/// The same with the Preview's commission and slippage on every fill (a slippage large enough
/// to move the fill price over an exit's threshold too).
#[test]
fn exit_return_with_costs_over_a_session_nobody_traded_on_is_the_previews_round_trip() {
    round_trips_over_a_halt(Some((0.001, 10.0)), &[5, 18], 2..18);
    round_trips_over_a_halt(Some((0.0, 300.0)), &[5, 18], 2..18);
}

/// The same across the 1:2 split of session 40, the halt before it, on it or after it.
#[test]
fn exit_return_over_a_session_nobody_traded_on_and_a_split_is_the_previews_round_trip() {
    round_trips_over_a_halt(None, &[30, 34, 36, 38], 2..12);
    round_trips_over_a_halt(Some((0.001, 10.0)), &[34, 38], 2..12);
}

/// Every halt `halts` sessions after the signal against the Preview's round trip; the first
/// halt of the range is 2 sessions on, the one before is the buy's own session (its own test).
fn round_trips_over_a_halt(
    costs: Option<(f64, f64)>,
    signals: &[usize],
    halts: std::ops::Range<usize>,
) {
    let mut compared = 0;
    let mut differing = Vec::new();
    for &signal in signals {
        for halt in halts.start + signal..halts.end + signal {
            let (_root, mut view, sessions) = world_with(signal, Some(halt));
            for (k, exit) in EXITS.iter().enumerate() {
                let expected = preview_return(
                    &view,
                    &sessions,
                    signal,
                    exit,
                    costs.unwrap_or((0.0, 0.0)),
                    2,
                );
                let got = measure(&mut view, &sessions, signal, exit, costs, 2);
                let Bought::Return(expected) = expected else {
                    continue;
                };
                compared += 1;
                let same = match (expected, got) {
                    (Some(e), Some(g)) => (e - g).abs() < 1e-12,
                    (None, None) => true,
                    _ => false,
                };
                if !same {
                    differing.push(format!(
                        "signal {signal}, halt {halt}, exit {k}: preview {expected:?}, measure {got:?}"
                    ));
                }
            }
        }
    }
    assert!(compared > 50, "{compared}");
    assert!(
        differing.is_empty(),
        "{} of {compared} round trips differ, the first ones:\n{}",
        differing.len(),
        differing
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// A session nobody traded on after every exit's horizon (15 sessions at most) changes
/// nothing: the round trips are those of the world without it, and the Preview's.
#[test]
fn exit_return_with_a_session_nobody_traded_on_after_the_sale_is_what_it_was() {
    let mut compared = 0;
    for signal in [5, 10, 18] {
        let (_root, mut plain, sessions) = world_with(signal, None);
        let without: Vec<Option<f64>> = EXITS
            .iter()
            .map(|exit| measure(&mut plain, &sessions, signal, exit, None, 2))
            .collect();
        for halt in signal + 20..signal + 30 {
            let (_root, mut view, sessions) = world_with(signal, Some(halt));
            for (k, exit) in EXITS.iter().enumerate() {
                let got = measure(&mut view, &sessions, signal, exit, None, 2);
                assert_eq!(
                    got, without[k],
                    "signal {signal}, halt {halt}, exit {k}: with the halt {got:?}, without {:?}",
                    without[k]
                );
                if let Bought::Return(expected) =
                    preview_return(&view, &sessions, signal, exit, (0.0, 0.0), 2)
                {
                    assert_eq!(expected.is_some(), got.is_some());
                    if let (Some(e), Some(g)) = (expected, got) {
                        assert!((e - g).abs() < 1e-12);
                    }
                    compared += 1;
                }
            }
        }
    }
    assert!(compared > 100, "{compared}");
}

/// The session after the decision is the one nobody traded on: the buy decided at the close
/// expires at that open (the exchange took none of the orders over), so the Preview has no
/// fill and `exit_return` has no position: unknown in both.
#[test]
fn a_buy_decided_before_a_session_nobody_traded_on_is_not_bought_by_either() {
    for signal in [5, 10, 18, 22] {
        let (_root, mut view, sessions) = world_with(signal, Some(signal + 1));
        for (k, exit) in EXITS.iter().enumerate() {
            // The Preview's buy expired at the halted session's open (no open price): no
            // fill, the round trip unknown.
            assert!(
                matches!(
                    preview_return(&view, &sessions, signal, exit, (0.0, 0.0), 2),
                    Bought::Return(None)
                ),
                "signal {signal}, exit {k}: the Preview bought"
            );
            assert_eq!(
                measure(&mut view, &sessions, signal, exit, None, 2),
                None,
                "signal {signal}, exit {k}"
            );
        }
    }
}

/// `exit_peak` / `exit_trough` over a session nobody traded on: the extremes of the sessions
/// held that have rows (the halted one has none), from the fill's open until the sale's open,
/// the sale being the session the return says (the single-stage exits).
#[test]
fn exit_peak_and_trough_over_a_session_nobody_traded_on_are_those_of_the_held_sessions() {
    let adjusted = |t: usize| if t < SPLIT { 0.5 } else { 1.0 };
    let mut checked = 0;
    for signal in [5, 10, 18, 22] {
        for halt in signal + 2..signal + 18 {
            let (_root, mut view, sessions) = world_with(signal, Some(halt));
            for (k, exit) in EXITS.iter().enumerate().skip(1) {
                let declarations = if exit.snapshots.is_empty() {
                    IMPORT.to_owned()
                } else {
                    format!("{IMPORT}\n{}", exit.snapshots)
                };
                let query = json!({
                    "kind": "search",
                    "period": {"from": sessions[signal].to_string(), "to": sessions[signal].to_string()},
                    "where": "s.volume >= 2000",
                    "exits": {"x": {"declarations": declarations, "exit_held": exit.exit,
                                    "horizon": 60, "lots": 2}},
                    "measure": {"r": "exit_return(x)", "hi": "exit_peak(x)", "lo": "exit_trough(x)"},
                    "agg": {"n": "count()", "r": "mean(r)", "hi": "mean(hi)", "lo": "mean(lo)"},
                });
                let search = compile(&query).unwrap_or_else(|e| panic!("{e}"));
                let out = run(&mut view, None, &search).unwrap_or_else(|e| panic!("{e}"));
                let col = |name: &str| out.columns.iter().position(|c| c == name).unwrap();
                let get = |name: &str| out.rows[0][col(name)].as_f64();
                let (Some(r), Some(hi), Some(lo)) = (get("r"), get("hi"), get("lo")) else {
                    continue;
                };
                let has_row = |t: usize| t != halt && !GAP.contains(&t);
                let fill = signal + 1;
                let entry = prices(fill).0 * adjusted(fill);
                // The session the sale fills on: the open that gives the return.
                let sale = (fill + 1..sessions.len())
                    .filter(|&t| has_row(t))
                    .find(|&t| (prices(t).0 * adjusted(t) / entry - 1.0 - r).abs() < 1e-12)
                    .unwrap_or_else(|| panic!("signal {signal}, halt {halt}, exit {k}: no sale"));
                let held: Vec<usize> = (fill..sale).filter(|&t| has_row(t)).collect();
                let high = held
                    .iter()
                    .map(|&t| prices(t).1 * adjusted(t))
                    .fold(f64::MIN, f64::max);
                let low = held
                    .iter()
                    .map(|&t| (prices(t).0.min(prices(t).2) - 3.0) * adjusted(t))
                    .fold(f64::MAX, f64::min);
                assert!(
                    (hi - (high / entry - 1.0)).abs() < 1e-12,
                    "signal {signal}, halt {halt}, exit {k}: peak {hi}, expected {}",
                    high / entry - 1.0
                );
                assert!(
                    (lo - (low / entry - 1.0)).abs() < 1e-12,
                    "signal {signal}, halt {halt}, exit {k}: trough {lo}, expected {}",
                    low / entry - 1.0
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 100, "{checked}");
}

/// With costs, the round trip after the Preview's commission and slippage on every fill.
#[test]
fn exit_return_with_costs_is_the_previews_round_trip_after_them() {
    round_trips(Some((0.001, 10.0)));
    // A slippage large enough to move the fill price over an exit's threshold: the rules
    // read the entry price the Preview filled at (the open with the slippage).
    round_trips(Some((0.0, 300.0)));
}

fn round_trips(costs: Option<(f64, f64)>) {
    let mut compared = 0;
    for signal in [5, 10, 18, 22, 24, 30, 35, 38, 39, 45, 52] {
        let (_root, mut view, sessions) = world(signal);
        for (k, exit) in EXITS.iter().enumerate() {
            let expected = preview_return(
                &view,
                &sessions,
                signal,
                exit,
                costs.unwrap_or((0.0, 0.0)),
                2,
            );
            let got = measure(&mut view, &sessions, signal, exit, costs, 2);
            let Bought::Return(expected) = expected else {
                assert!(exit.exit1.is_none() && !exit.exit.contains("position"));
                continue;
            };
            match (expected, got) {
                (Some(e), Some(g)) => {
                    assert!(
                        (e - g).abs() < 1e-12,
                        "signal {signal}, exit {k}: preview {e}, measure {g}"
                    );
                    compared += 1;
                }
                (None, None) => compared += 1,
                (e, g) => panic!("signal {signal}, exit {k}: preview {e:?}, measure {g:?}"),
            }
        }
    }
    // Every exit here is read only while held (`exit_held`): it never stops a buy, so the
    // round trips that the old Exit (which stopped the buy when it could not be read) left
    // out are compared too.
    assert_eq!(compared, 88);
}

/// The lots a position holds are counted again after a split (a 1:2 split of one lot is two
/// lots, so an exit1 can sell one of them): the Preview's round trips for 1, 3 and 5 lots
/// bought before the split, and the ones bought after it, against the measure's.
#[test]
fn exit_return_counts_the_lots_again_after_a_split() {
    let exit = &EXITS[0];
    assert!(exit.exit1.is_some());
    let mut diffs = Vec::new();
    for lots in [1_u64, 3, 5] {
        for signal in [30, 35, 38, 39, 45, 52] {
            let (_root, mut view, sessions) = world(signal);
            let expected = preview_return(&view, &sessions, signal, exit, (0.0, 0.0), lots);
            let got = measure(&mut view, &sessions, signal, exit, None, lots);
            let Bought::Return(expected) = expected else {
                continue;
            };
            let same = match (expected, got) {
                (Some(e), Some(g)) => (e - g).abs() < 1e-12,
                (None, None) => true,
                _ => false,
            };
            if !same {
                diffs.push(format!(
                    "lots {lots}, signal {signal}: preview {expected:?}, measure {got:?}"
                ));
            }
        }
    }
    assert!(diffs.is_empty(), "{}", diffs.join("\n"));
}

/// `qrp_qql::run` with the measures both with the rows and in a pass of their own, and the
/// `median`s' and `quantile`s' values both in their groups and once for all the tables: the
/// same output (or the same refusal) every way.
fn run(
    view: &mut View,
    settings: Option<&qrp_dsl::Settings>,
    search: &qrp_qql::Search,
) -> Result<qrp_qql::Output, qrp_qql::QqlError> {
    use qrp_qql::{Passes, Share};
    let one = qrp_qql::run_with(view, settings, search, Passes::One, Share::Never);
    let two = qrp_qql::run_with(view, settings, search, Passes::Two, Share::Never);
    assert_eq!(one, two, "the measures in a pass of their own");
    let shared = qrp_qql::run_with(view, settings, search, Passes::One, Share::Always);
    assert_eq!(one, shared, "the values once for all the tables");
    let both = qrp_qql::run_with(view, settings, search, Passes::Two, Share::Always);
    assert_eq!(one, both, "both");
    one
}

/// The costs are checked and written in the canonical query only when above 0 (zero costs
/// are the query without them).
#[test]
fn exit_costs_are_checked_and_written_only_when_given() {
    let query = |costs: Value| {
        let mut x = json!({"exit": "s.close < rolling_mean(s.close, 5)", "horizon": 20});
        for (k, v) in costs.as_object().unwrap() {
            x[k] = v.clone();
        }
        json!({
            "kind": "search",
            "period": {"from": "2024-01-15", "to": "2024-02-15"},
            "exits": {"x": x},
            "measure": {"r": "exit_return(x)"},
            "agg": {"r": "mean(r)"},
        })
    };
    let plain = compile(&query(json!({}))).unwrap();
    assert!(
        plain.canonical["exits"]["x"]
            .get("commission_rate")
            .is_none()
    );
    // Zero costs are none: the same query.
    let zero = compile(&query(json!({"slippage_bps": 0, "commission_rate": 0.0}))).unwrap();
    assert_eq!(zero.id, plain.id);
    let some = compile(&query(json!({"slippage_bps": 5}))).unwrap();
    assert_eq!(some.canonical["exits"]["x"]["commission_rate"], json!(0.0));
    assert_eq!(some.canonical["exits"]["x"]["slippage_bps"], json!(5.0));
    let (_root, mut view, _) = world(10);
    let rows = run(&mut view, None, &plain).unwrap().rows;
    assert!(rows[0][0].is_f64(), "{rows:?}");
    assert_eq!(rows, run(&mut view, None, &zero).unwrap().rows);
    for bad in [
        json!({"commission_rate": 1.0}),
        json!({"commission_rate": -0.001}),
        json!({"slippage_bps": 10_000}),
        json!({"slippage_bps": "5"}),
    ] {
        let err = compile(&query(bad.clone())).err().unwrap();
        assert_eq!(err.code, "QQL_INVALID_QUERY", "{bad}");
    }
}

/// `exit_state(e)` says why `exit_return(e)` is known or not: 0 sold, 1 no open on the fill
/// session, 2 no session after the decision day, 3 the data ends before the horizon, 4 not
/// sold by a horizon the data covers. The return beside it is the one without the state.
#[test]
fn exit_state_says_why_the_return_is_unknown() {
    let last = calendar().iter().filter(|(_, d)| *d == 1).count() - 1;
    let state = |signal: usize,
                 exit: &str,
                 horizon: usize,
                 with_state: bool|
     -> (f64, Option<f64>) {
        let (_root, mut view, sessions) = world(signal);
        let mut measure = json!({"r": "exit_return(x)"});
        let mut agg = json!({"n": "count()", "r": "mean(r)", "k": "known(r)"});
        if with_state {
            measure["st"] = json!("exit_state(x)");
            agg["st"] = json!("mean(st)");
        }
        let query = json!({
            "kind": "search",
            "period": {"from": sessions[signal].to_string(), "to": sessions[signal].to_string()},
            "where": "s.volume >= 2000",
            "exits": {"x": {"declarations": IMPORT, "exit_held": exit, "horizon": horizon}},
            "measure": measure,
            "agg": agg,
        });
        let search = compile(&query).unwrap_or_else(|e| panic!("{e}"));
        let out = run(&mut view, None, &search).unwrap_or_else(|e| panic!("{e}"));
        let col = |name: &str| out.columns.iter().position(|c| c == name).unwrap();
        assert_eq!(out.rows[0][col("n")], json!(1), "signal {signal}");
        let r = out.rows[0][col("r")].as_f64();
        let st = if with_state {
            out.rows[0][col("st")].as_f64().unwrap()
        } else {
            f64::NAN
        };
        (st, r)
    };
    let cases = [
        (5, "s.close > 0", 3, 0.0),
        (5, "s.close < 0", 3, 4.0),
        (GAP[0] - 1, "s.close > 0", 3, 1.0),
        (last - 1, "s.close < 0", 3, 3.0),
        (last, "s.close < 0", 3, 2.0),
    ];
    for (signal, exit, horizon, expected) in cases {
        let (st, r) = state(signal, exit, horizon, true);
        assert_eq!(st, expected, "signal {signal}, exit `{exit}`");
        assert_eq!(r.is_some(), expected == 0.0, "signal {signal}");
        // The return is the same without the state.
        assert_eq!(r, state(signal, exit, horizon, false).1, "signal {signal}");
    }
}

/// `exit_peak(e)` / `exit_trough(e)`: the highest high and the lowest low of the position of
/// `exit_return(e)` over its fill price (the open), minus 1, until the open of its sale; unknown
/// where the return is. The world's low is under the open and the close by 3.
#[test]
fn exit_peak_and_trough_are_the_extremes_of_the_held_sessions() {
    let sessions = {
        let (_root, _view, sessions) = world(5);
        sessions
    };
    let measures = |signal: usize, exit: &str, horizon: usize| -> (Option<f64>, Option<f64>) {
        let (_root, mut view, _) = world(signal);
        let query = json!({
            "kind": "search",
            "period": {"from": sessions[signal].to_string(), "to": sessions[signal].to_string()},
            "where": "s.volume >= 2000",
            "exits": {"x": {"declarations": IMPORT, "exit_held": exit, "horizon": horizon}},
            "measure": {"r": "exit_return(x)", "hi": "exit_peak(x)", "lo": "exit_trough(x)"},
            "agg": {"n": "count()", "r": "mean(r)", "hi": "mean(hi)", "lo": "mean(lo)"},
        });
        let search = compile(&query).unwrap_or_else(|e| panic!("{e}"));
        let out = run(&mut view, None, &search).unwrap_or_else(|e| panic!("{e}"));
        let col = |name: &str| out.columns.iter().position(|c| c == name).unwrap();
        assert_eq!(out.rows[0][col("n")], json!(1), "signal {signal}");
        (
            out.rows[0][col("hi")].as_f64(),
            out.rows[0][col("lo")].as_f64(),
        )
    };
    // Bought at the open of session 6, held through the close of session 8 (the Exit decides
    // after 2 sessions held) and sold at the open of session 9.
    let (open, ..) = prices(6);
    let held = [6, 7, 8];
    let high = held.iter().map(|&t| prices(t).1).fold(f64::MIN, f64::max);
    let low = held
        .iter()
        .map(|&t| prices(t).0.min(prices(t).2) - 3.0)
        .fold(f64::MAX, f64::min);
    let (peak, trough) = measures(5, "position.bars_held >= 2", 6);
    assert!(
        (peak.unwrap() - (high / open - 1.0)).abs() < 1e-12,
        "{peak:?}"
    );
    assert!(
        (trough.unwrap() - (low / open - 1.0)).abs() < 1e-12,
        "{trough:?}"
    );
    // Across the 1:2 split of session 40 the extremes are of the adjusted prices (the
    // sessions before it are halved).
    let adjusted = |t: usize| if t < SPLIT { 0.5 } else { 1.0 };
    let held = [38, 39, 40];
    let (open, ..) = prices(38);
    let high = held
        .iter()
        .map(|&t| prices(t).1 * adjusted(t))
        .fold(f64::MIN, f64::max);
    let low = held
        .iter()
        .map(|&t| (prices(t).0.min(prices(t).2) - 3.0) * adjusted(t))
        .fold(f64::MAX, f64::min);
    let (peak, trough) = measures(37, "position.bars_held >= 2", 6);
    let entry = open * adjusted(38);
    assert!(
        (peak.unwrap() - (high / entry - 1.0)).abs() < 1e-12,
        "{peak:?}"
    );
    assert!(
        (trough.unwrap() - (low / entry - 1.0)).abs() < 1e-12,
        "{trough:?}"
    );
    // Unknown where the return is: not sold by the horizon, and not bought.
    assert_eq!(measures(5, "s.close < 0", 3), (None, None));
    assert_eq!(measures(GAP[0] - 1, "s.close > 0", 3), (None, None));
}

/// What the generated exits of `exit_return` are against the Preview: for every Strategy a
/// generator makes (the `exit_held`, `exit1`, a snapshot and a track, of the market and the
/// position), neither way panics, and when both run the round trip is the same one. A refusal
/// of the measure (the exits it cannot give a value for: 旧番号 1687, 旧番号 1688) is counted and left.
///
/// `EXIT_SEED` (default 1) and `EXIT_N` (default 150) set what is made.
#[test]
fn generated_exits_are_the_previews_round_trip_or_refused() {
    use exprgen::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let env = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (seed, count) = (env("EXIT_SEED", 1), env("EXIT_N", 150) as usize);
    // The prices are about 1000: the constants of the expressions are scaled to them.
    set_price_scale(95.0);
    std::panic::set_hook(Box::new(|_| {}));
    let mut r = Rng::new(seed);
    let signals = [5, 10, 18, 22, 30, 45];
    // Each signal's world, whole and with a session nobody traded on (K37) after it.
    let worlds: Vec<_> = signals
        .iter()
        .flat_map(|&s| {
            [None, Some(s + 3), Some(s + 7), Some(s + 12)]
                .map(|halt| (s, halt, world_with(s, halt)))
        })
        .collect();
    let (mut compared, mut refused, mut skipped, mut sold) = (0, 0, 0, 0);
    let mut failures = Vec::new();
    let mut refusals = std::collections::BTreeMap::new();
    for n in 0..count {
        let (signal, halt, (_root, view, sessions)) = &worlds[r.below(worlds.len())];
        let signal = *signal;
        let held_reads = Reads {
            position: true,
            snapshot: r.chance(4),
            track: r.chance(4),
        };
        let market = Reads {
            position: false,
            snapshot: false,
            track: false,
        };
        let mut declarations = String::new();
        if held_reads.snapshot {
            declarations.push_str(&format!(
                "snapshot base = {}\n",
                price(&mut r, 2, market).render()
            ));
        }
        if held_reads.track {
            declarations.push_str(&format!(
                "track top = max({})\n",
                price(&mut r, 2, market).render()
            ));
        }
        let held = cond(&mut r, 3, held_reads);
        let held_text = {
            let mut t = held.render();
            if held_reads.snapshot {
                t = format!("({t}) | s.close < position.snap.base");
            }
            if held_reads.track {
                t = format!(
                    "({t}) | (is_known(position.track.top) & s.close < position.track.top)"
                );
            }
            t
        };
        let exit1 = r.chance(3).then(|| cond(&mut r, 3, held_reads).render());
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let exit = Exit {
            snapshots: leak(declarations.trim_end().to_owned()),
            exit: leak(held_text.clone()),
            exit1: exit1.clone().map(leak),
        };
        let label = format!(
            "#{n} signal {signal} halt {halt:?}: declarations [{}] exit_held {held_text} exit1 {exit1:?}",
            declarations.trim_end().replace('\n', "; ")
        );
        let expected = catch_unwind(AssertUnwindSafe(|| {
            preview_return(view, sessions, signal, &exit, (0.0, 0.0), 2)
        }));
        let expected = match expected {
            Ok(bought) => bought,
            Err(payload) => {
                let what = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_default();
                // The comparison's own assertions and the Preview's refusals leave the case.
                if what.contains("lots bought")
                    || what.starts_with("signal ")
                    || what.contains("DSL_")
                    || what.contains("STRATEGY_")
                {
                    skipped += 1;
                } else {
                    failures.push(format!("the Preview panics: {what}\n  {label}"));
                }
                continue;
            }
        };
        let Bought::Return(expected) = expected else {
            skipped += 1;
            continue;
        };
        let mut view = DataPlane::new(_root.path()).open_view().unwrap();
        let got = catch_unwind(AssertUnwindSafe(|| {
            let declarations = if exit.snapshots.is_empty() {
                IMPORT.to_owned()
            } else {
                format!("{IMPORT}\n{}", exit.snapshots)
            };
            // The horizon reaches past the last session: the Preview sells whenever its Exit says,
            // and exit_return sells within its horizon only.
            let query = json!({
                "kind": "search",
                "period": {"from": sessions[signal].to_string(), "to": sessions[signal].to_string()},
                "where": "s.volume >= 2000",
                "exits": {"x": {"declarations": declarations, "exit_held": exit.exit, "exit1": exit.exit1, "horizon": 120, "lots": 2}},
                "measure": {"r": "exit_return(x)"},
                "agg": {"n": "count()", "r": "mean(r)"},
            });
            compile(&query)
                .and_then(|search| run_checked(&mut view, &search))
                .map(|out| out.rows[0][1].as_f64())
        }));
        match got {
            Err(payload) => {
                let what = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_default();
                failures.push(format!("exit_return panics: {what}\n  {label}"));
            }
            Ok(Err(e)) => {
                refused += 1;
                *refusals.entry(e.code.to_string()).or_insert(0usize) += 1;
            }
            Ok(Ok(got)) => {
                compared += 1;
                sold += usize::from(expected.is_some());
                let same = match (expected, got) {
                    (Some(e), Some(g)) => (e - g).abs() < 1e-12,
                    (None, None) => true,
                    _ => false,
                };
                if !same {
                    failures.push(format!(
                        "preview {expected:?}, exit_return {got:?}\n  {label}"
                    ));
                }
            }
        }
    }
    let _ = std::panic::take_hook();
    println!(
        "EXIT|seed={seed} n={count} compared={compared} sold={sold} refused={refused} {refusals:?} skipped={skipped} failures={}",
        failures.len()
    );
    assert!(
        failures.is_empty(),
        "EXIT_SEED={seed} EXIT_N={count}\n{}",
        failures.join("\n")
    );
}

/// [`run`] without its panics for a refusal.
fn run_checked(
    view: &mut View,
    search: &qrp_qql::Search,
) -> Result<qrp_qql::Output, qrp_qql::QqlError> {
    use qrp_qql::{Passes, Share};
    qrp_qql::run_with(view, None, search, Passes::One, Share::Never)
}

/// The Preview's first purchase on `signal` and what the Preview sold of it, in a world where the
/// Entry fires again while it is held (the Preview adds to the position by default and averages
/// the entry price): the first lot's return is the average price of the sales over the first
/// purchase's price (no costs). `None` when the position is still held at the end. `Err` when the
/// Preview does not buy on `signal` or refuses the Strategy.
fn preview_first_lot(
    view: &View,
    sessions: &[Date],
    signal: usize,
    exit: &Exit,
) -> Result<Option<f64>, String> {
    let definition = Definition {
        chart_reads: Vec::new(),
        exit_held: Some(exit.exit.into()),
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: format!("{IMPORT}\n{}", exit.snapshots),
        filter: None,
        entry: "linear_score(s.volume, 1000, 2000)".into(),
        exit: String::new(),
        exit1: exit.exit1.map(str::to_owned),
        entry_threshold: Threshold::Value(0.5),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    };
    let request = PreviewRequest {
        holding: Default::default(),
        from: sessions[signal],
        to: *sessions.last().unwrap(),
        initial_cash: 3_000_000u64.to_string().parse::<Decimal>().unwrap(),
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
    .map_err(|e| e.to_string())?;
    let read = PreviewArea::open(area.path()).unwrap();
    let (fills, orders) = (read.fills().unwrap(), read.orders().unwrap());
    let Some(first) = fills.first() else {
        return Err("no purchase".into());
    };
    if std::env::var("EXIT_FILLS").is_ok() {
        for f in &fills {
            let o = orders.iter().find(|o| o.order_id == f.order_id).unwrap();
            println!(
                "    FILL {} {} {:.2} {}",
                f.fill_time, f.quantity, f.price, o.reason
            );
        }
    }
    // The first purchase's shares are sold first (the sales in the order of the fills; the shares
    // an add bought are sold after them, at the sale that sells them). Shares and prices on the
    // first purchase's basis: the sessions from the split on count the shares twice (1:2) and the
    // prices by half.
    let split = sessions[SPLIT].to_string();
    let (mut left, mut yen) = (first.quantity as f64, 0.0);
    for fill in &fills[1..] {
        let order = orders.iter().find(|o| o.order_id == fill.order_id).unwrap();
        if order.direction == "BUY" {
            continue;
        }
        let ratio = if fill.fill_time.as_str() >= split.as_str() {
            2.0
        } else {
            1.0
        };
        let sold = (-fill.quantity as f64 / ratio).min(left);
        yen += sold * fill.price * ratio;
        left -= sold;
        if left <= 1e-9 {
            return Ok(Some(yen / first.quantity as f64 / first.price - 1.0));
        }
    }
    Ok(None)
}

/// What `exit_return` is against the Preview where the Preview does what `exit_return` does not:
/// the Entry fires again while the first purchase is held (the Preview adds and averages the
/// entry price; `exit_return` buys once), across a split. For the generated exits: when
/// `exit_return` gives a value and tells nothing of the exit (no `exit_notes`) and does not refuse
/// it, the value is the Preview's return of the first lot (旧Issue 1704).
///
/// `EXIT_SEED` (default 1) and `EXIT_N` (default 150) set what is made.
#[test]
fn generated_exits_are_the_previews_first_lot_where_the_preview_adds() {
    use exprgen::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let env = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (seed, count) = (env("EXIT_SEED", 1), env("EXIT_N", 150) as usize);
    set_price_scale(95.0);
    std::panic::set_hook(Box::new(|_| {}));
    let mut r = Rng::new(seed);
    // The first signal, the others while it is held; the last two straddle the split (SPLIT).
    let signals: [&[usize]; 6] = [
        &[5, 7, 10],
        &[10, 13, 16],
        &[18, 19, 24],
        &[22, 30, 33],
        &[30, 35, 43],
        &[36, 38, 41],
    ];
    let worlds: Vec<_> = signals
        .iter()
        .flat_map(|&s| [None, Some(s[0] + 9)].map(|halt| (s, halt, world_signals(s, halt))))
        .collect();
    let (mut compared, mut refused, mut noted, mut skipped, mut sold) = (0, 0, 0, 0, 0);
    let (mut noted_differ, mut differ, mut excluded) = (0, 0, 0);
    let (mut averaged, mut averaged_differ) = (0, 0);
    let mut failures = Vec::new();
    for n in 0..count {
        let (signals, halt, (_root, _view, sessions)) = &worlds[r.below(worlds.len())];
        let signal = signals[0];
        let held_reads = Reads {
            position: true,
            snapshot: r.chance(4),
            track: r.chance(4),
        };
        let market = Reads {
            position: false,
            snapshot: false,
            track: false,
        };
        let mut declarations = String::new();
        if held_reads.snapshot {
            declarations.push_str(&format!(
                "snapshot base = {}\n",
                price(&mut r, 2, market).render()
            ));
        }
        if held_reads.track {
            declarations.push_str(&format!(
                "track top = max({})\n",
                price(&mut r, 2, market).render()
            ));
        }
        let mut held_text = cond(&mut r, 3, held_reads).render();
        if held_reads.snapshot {
            held_text = format!("({held_text}) | s.close < position.snap.base");
        }
        if held_reads.track {
            held_text = format!(
                "({held_text}) | (is_known(position.track.top) & s.close < position.track.top)"
            );
        }
        let exit1 = r.chance(3).then(|| cond(&mut r, 3, held_reads).render());
        // The Preview's add averages the entry price (`position.entry_price`), and `exit_return`
        // buys once: an Exit that reads it is the Preview's own when no add changed it, and
        // otherwise not. Counted apart (the exits that read `first_entry_price` are compared).
        let reads_entry_price = held_text
            .replace("first_entry_price", "")
            .contains("position.entry_price")
            || exit1.as_deref().is_some_and(|e| {
                e.replace("first_entry_price", "")
                    .contains("position.entry_price")
            });
        // A branch only an add can take: the entry price averaged by an add is not the first
        // purchase's (`exit_return` buys once, so its two are the same).
        if r.chance(3) {
            let bound = 1000 + r.below(200);
            held_text = format!(
                "({held_text}) | (position.entry_price != position.first_entry_price & s.close < {bound})"
            );
        }
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let exit = Exit {
            snapshots: leak(declarations.trim_end().to_owned()),
            exit: leak(held_text.clone()),
            exit1: exit1.clone().map(leak),
        };
        let label = format!(
            "#{n} signals {signals:?} halt {halt:?}: declarations [{}] exit_held {held_text} exit1 {exit1:?}",
            declarations.trim_end().replace('\n', "; ")
        );
        // The lots a position holds are what the query says (`lots`) for `exit_return` and the
        // Preview's own for the Preview (qql.md 2.8): not compared.
        if held_text.contains("position.lots")
            || exit1
                .as_deref()
                .is_some_and(|e| e.contains("position.lots"))
        {
            excluded += 1;
            continue;
        }
        let view = DataPlane::new(_root.path()).open_view().unwrap();
        let expected = catch_unwind(AssertUnwindSafe(|| {
            preview_first_lot(&view, sessions, signal, &exit)
        }));
        let expected = match expected {
            Ok(Ok(expected)) => expected,
            Ok(Err(_)) => {
                skipped += 1;
                continue;
            }
            Err(payload) => {
                let what = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_default();
                failures.push(format!("the Preview panics: {what}\n  {label}"));
                continue;
            }
        };
        let mut view = view;
        let got = catch_unwind(AssertUnwindSafe(|| {
            let declarations = if exit.snapshots.is_empty() {
                IMPORT.to_owned()
            } else {
                format!("{IMPORT}\n{}", exit.snapshots)
            };
            let query = json!({
                "kind": "search",
                "period": {"from": sessions[signal].to_string(), "to": sessions[signal].to_string()},
                "where": "s.volume >= 2000",
                "exits": {"x": {"declarations": declarations, "exit_held": exit.exit, "exit1": exit.exit1, "horizon": 120, "lots": 2}},
                "measure": {"r": "exit_return(x)"},
                "agg": {"n": "count()", "r": "mean(r)"},
            });
            compile(&query)
                .and_then(|search| run_checked(&mut view, &search))
                .map(|out| (out.rows[0][1].as_f64(), !out.exit_notes.is_empty()))
        }));
        match got {
            Err(payload) => {
                let what = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_default();
                failures.push(format!("exit_return panics: {what}\n  {label}"));
            }
            Ok(Err(_)) => refused += 1,
            Ok(Ok((got, has_notes))) => {
                let same = match (expected, got) {
                    (Some(e), Some(g)) => (e - g).abs() < 1e-9,
                    (None, None) => true,
                    _ => false,
                };
                if has_notes {
                    noted += 1;
                    noted_differ += usize::from(!same);
                    continue;
                }
                if reads_entry_price {
                    averaged += 1;
                    averaged_differ += usize::from(!same);
                    continue;
                }
                compared += 1;
                sold += usize::from(expected.is_some());
                if !same {
                    differ += 1;
                    failures.push(format!(
                        "preview {expected:?}, exit_return {got:?}\n  {label}"
                    ));
                }
            }
        }
    }
    let _ = std::panic::take_hook();
    println!(
        "EXITADD|seed={seed} n={count} compared={compared} sold={sold} refused={refused} noted={noted} noted_differ={noted_differ} excluded_lots={excluded} entry_price_read={averaged} entry_price_read_differ={averaged_differ} skipped={skipped} differ={differ} failures={}",
        failures.len()
    );
    assert!(
        failures.is_empty(),
        "EXIT_SEED={seed} EXIT_N={count}\n{}",
        failures.join("\n")
    );
}
