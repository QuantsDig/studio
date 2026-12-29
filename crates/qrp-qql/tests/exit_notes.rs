//! What `exit_return` tells of an exit's branches it can never take (`exit_notes` of the answer):
//! a condition that only the horizon (`position.bars_held`), a split or a consolidation
//! (`position.lots`) or a buy that is never added to (`position.entry_price`,
//! `position.first_entry_price`) could meet, and the positions whose snapshot was not known on
//! the decision day. A note changes no value (the answer's rows are those of the exit without the
//! branch) and an exit that has nothing to tell has no `exit_notes` in its answer.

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

fn notes_of(answer: &Value) -> Vec<(String, String, String)> {
    answer
        .get("exit_notes")
        .and_then(Value::as_array)
        .map(|notes| {
            notes
                .iter()
                .map(|n| {
                    (
                        n["kind"].as_str().unwrap().to_owned(),
                        n["role"].as_str().unwrap_or("").to_owned(),
                        n["condition"].as_str().unwrap_or("").to_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

const BASE_HELD: &str = "s.close < position.entry_price * 0.5";

/// (the dead condition, the exit1, lots, horizon, the kind it is told as, the condition as read)
type Case = (
    &'static str,
    Option<&'static str>,
    Option<u64>,
    u64,
    &'static str,
    &'static str,
);

#[test]
fn a_branch_that_cannot_be_taken_is_told_and_changes_no_value() {
    let cases: [Case; 12] = [
        (
            "position.bars_held >= 9",
            None,
            None,
            10,
            "bars_held",
            "position.bars_held >= 9",
        ),
        (
            "position.bars_held > 8",
            None,
            None,
            10,
            "bars_held",
            "position.bars_held > 8",
        ),
        (
            "position.bars_held == 9",
            None,
            None,
            10,
            "bars_held",
            "position.bars_held == 9",
        ),
        (
            "10 <= position.bars_held",
            None,
            None,
            10,
            "bars_held",
            "position.bars_held >= 10",
        ),
        (
            "position.lots >= 3",
            None,
            None,
            10,
            "lots",
            "position.lots >= 3",
        ),
        (
            "position.lots > 2",
            None,
            Some(2),
            10,
            "lots",
            "position.lots > 2",
        ),
        (
            "position.stage == 1 & position.lots >= 2",
            Some(EXIT1),
            None,
            10,
            "lots",
            "(position.stage == 1 & position.lots >= 2)",
        ),
        (
            "position.stage == 1 & position.lots == 3",
            Some(EXIT1),
            Some(3),
            10,
            "lots",
            "(position.stage == 1 & position.lots == 3)",
        ),
        (
            "position.entry_price != position.first_entry_price",
            None,
            None,
            10,
            "entry_prices",
            "position.entry_price != position.first_entry_price",
        ),
        (
            "position.first_entry_price < position.entry_price",
            None,
            None,
            10,
            "entry_prices",
            "position.first_entry_price < position.entry_price",
        ),
        (
            "position.bars_held >= 19",
            None,
            None,
            20,
            "bars_held",
            "position.bars_held >= 19",
        ),
        (
            "position.bars_held >= 5",
            None,
            None,
            6,
            "bars_held",
            "position.bars_held >= 5",
        ),
    ];
    let (_root, mut view, _) = world(&[5, 10, 18, 22]);
    for (text, exit1, lots, horizon, kind, condition) in cases {
        let with = answer(
            &mut view,
            &exit_query(
                &format!("{BASE_HELD} | {text}"),
                exit1,
                lots,
                horizon,
                IMPORT,
            ),
        );
        let without = answer(
            &mut view,
            &exit_query(BASE_HELD, exit1, lots, horizon, IMPORT),
        );
        assert_eq!(with["rows"], without["rows"], "`{text}`: the value");
        assert_eq!(with["columns"], without["columns"], "`{text}`");
        let notes = notes_of(&with);
        assert_eq!(
            notes,
            vec![(
                kind.to_owned(),
                "exit_held".to_owned(),
                condition.to_owned()
            )],
            "`{text}`"
        );
        assert!(without.get("exit_notes").is_none(), "`{text}`: {without}");
        // The note names the exit and says what it is.
        let note = &with["exit_notes"][0];
        assert_eq!(note["exit"], "x");
        assert!(note["message"].as_str().unwrap().contains(condition));
    }
}

/// The edge: a condition the last judged session can meet is not told.
#[test]
fn a_branch_that_can_be_taken_is_not_told() {
    let met: [Case; 12] = [
        ("position.bars_held >= 8", None, None, 10, "", ""),
        ("position.bars_held > 7", None, None, 10, "", ""),
        ("position.bars_held == 8", None, None, 10, "", ""),
        ("position.bars_held >= 18", None, None, 20, "", ""),
        ("position.bars_held >= 3", None, None, 5, "", ""),
        ("position.lots >= 2", None, None, 10, "", ""),
        ("position.lots == 2", None, Some(2), 10, "", ""),
        ("position.lots >= 3", None, Some(3), 10, "", ""),
        (
            "position.stage == 1 & position.lots >= 1",
            Some(EXIT1),
            None,
            10,
            "",
            "",
        ),
        (
            "position.stage == 1 & position.lots == 2",
            Some(EXIT1),
            Some(3),
            10,
            "",
            "",
        ),
        (
            "position.entry_price >= position.first_entry_price",
            None,
            None,
            10,
            "",
            "",
        ),
        (
            "position.entry_price == position.first_entry_price",
            None,
            None,
            10,
            "",
            "",
        ),
    ];
    let (_root, mut view, _) = world(&[5, 10, 18, 22]);
    for (text, exit1, lots, horizon, _, _) in met {
        let with = answer(
            &mut view,
            &exit_query(
                &format!("{BASE_HELD} | {text}"),
                exit1,
                lots,
                horizon,
                IMPORT,
            ),
        );
        assert!(with.get("exit_notes").is_none(), "`{text}`: {with}");
    }
}

#[test]
fn an_exit1_that_sells_nothing_and_its_stage_1_are_told() {
    let (_root, mut view, _) = world(&[5, 10, 18, 22]);
    // One lot: half of it is no lot, exit1 sells nothing, and the stage 1 is never reached
    // (until a split gives a second lot).
    let with = answer(
        &mut view,
        &exit_query(
            "position.stage == 1 & s.close < position.high_since_entry * 0.97 | position.bars_held >= 5",
            Some(EXIT1),
            Some(1),
            30,
            IMPORT,
        ),
    );
    let kinds: Vec<(String, String)> = notes_of(&with).into_iter().map(|n| (n.0, n.1)).collect();
    assert!(
        kinds.contains(&("exit1_lots".to_owned(), "exit1".to_owned())),
        "{kinds:?}"
    );
    assert!(
        kinds.contains(&("lots".to_owned(), "exit_held".to_owned())),
        "{kinds:?}"
    );
    // The value is the one without the exit1.
    let without = answer(
        &mut view,
        &exit_query("position.bars_held >= 5", None, Some(1), 30, IMPORT),
    );
    assert_eq!(with["rows"], without["rows"]);
    // Two lots: exit1 sells one.
    let two = answer(
        &mut view,
        &exit_query("position.bars_held >= 5", Some(EXIT1), Some(2), 30, IMPORT),
    );
    assert!(two.get("exit_notes").is_none(), "{two}");
    // An exit1 branch that needs fewer lots than any position it is judged at has.
    let one = answer(
        &mut view,
        &exit_query(
            "position.bars_held >= 5",
            Some("position.lots <= 1 | s.close >= position.entry_price * 1.02"),
            None,
            30,
            IMPORT,
        ),
    );
    assert_eq!(
        notes_of(&one),
        vec![(
            "lots".to_owned(),
            "exit1".to_owned(),
            "position.lots <= 1".to_owned()
        )]
    );
}

#[test]
fn a_track_branch_is_told_as_the_exit_is() {
    let (_root, mut view, _) = world(&[5, 10, 18, 22]);
    let declarations = format!(
        "{IMPORT}\ntrack floor = max(s.low) when position.entry_price != position.first_entry_price"
    );
    let with = answer(
        &mut view,
        &exit_query(
            "is_known(position.track.floor) & s.close < position.track.floor | position.bars_held >= 5",
            None,
            None,
            30,
            &declarations,
        ),
    );
    assert_eq!(
        notes_of(&with),
        vec![(
            "entry_prices".to_owned(),
            "track floor".to_owned(),
            "position.entry_price != position.first_entry_price".to_owned()
        )]
    );
}

/// The exits of the tests of the values: nothing to tell, so nothing in the answer.
#[test]
fn an_exit_with_nothing_to_tell_has_no_notes() {
    let (_root, mut view, _) = world(&[5, 10, 18, 22]);
    for (held, exit1) in [
        ("position.bars_held >= 5", None),
        ("position.bars_held >= 8", None),
        (
            "s.close < position.entry_price * 0.97 | position.bars_held >= 8",
            Some(EXIT1),
        ),
        (
            "position.stage == 1 & s.close < position.high_since_entry * 0.97 | position.bars_held >= 8",
            Some(EXIT1),
        ),
        ("position.stage >= 1 | position.bars_held >= 8", Some(EXIT1)),
        (
            "position.stage == 0 & s.close < position.entry_price * 0.95 | position.bars_held >= 8",
            Some(EXIT1),
        ),
    ] {
        let answer = answer(&mut view, &exit_query(held, exit1, None, 10, IMPORT));
        assert!(answer.get("exit_notes").is_none(), "`{held}`: {answer}");
    }
}

/// With a snapshot unknown on some decision days, its count is told with the positions bought.
/// Every day is a decision day here, and the snapshot is unknown on the days whose volume is
/// 2000 (a division by zero): the signals.
#[test]
fn the_positions_whose_snapshot_was_unknown_are_counted() {
    let signals = [5usize, 10, 18, 22];
    let (_root, mut view, sessions) = world(&signals);
    let declarations = format!(
        "{IMPORT}\nsnapshot known = s.close * 0.9\nsnapshot mid = s.close * (s.volume / (s.volume - 2000))"
    );
    let first = sessions[2].to_string();
    let last = sessions[25].to_string();
    let mut query = exit_query(
        "s.close < position.snap.mid | s.close < position.snap.known * 0.5 | position.bars_held >= 5",
        None,
        None,
        10,
        &declarations,
    );
    query["period"] = json!({"from": first, "to": last});
    query["where"] = json!("s.volume >= 1000");
    let with = answer(&mut view, &query);
    let note = with["exit_notes"]
        .as_array()
        .expect("notes")
        .iter()
        .find(|n| n["kind"] == "snapshot_unknown")
        .unwrap_or_else(|| panic!("{with}"));
    assert_eq!(note["exit"], "x");
    assert_eq!(note["snapshot"], "mid");
    assert_eq!(note["unknown"], signals.len());
    // Decision days 2..=25, each bought on the next open.
    assert_eq!(note["positions"], 24);
    assert!(
        with["exit_notes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|n| n["snapshot"] != "known"),
        "{with}"
    );
    // The same exit with a snapshot that is always known: no note.
    let mut known = query.clone();
    known["exits"]["x"]["declarations"] = json!(format!(
        "{IMPORT}\nsnapshot known = s.close * 0.9\nsnapshot mid = s.close * 0.8"
    ));
    assert!(answer(&mut view, &known).get("exit_notes").is_none());
}

/// exit1 is judged on the same sessions as the Exit (the half is sold on the open after the
/// last one at the latest), so a condition on `position.bars_held` past it is the same dead
/// branch: told at 9 for a horizon of 10, not at 8.
#[test]
fn exit1_is_judged_on_the_sessions_the_exit_is() {
    let (_root, mut view, _) = world(&[5, 10, 18, 22]);
    let without = answer(
        &mut view,
        &exit_query(
            "s.close < position.entry_price * 0.5",
            None,
            None,
            10,
            IMPORT,
        ),
    );
    let live = answer(
        &mut view,
        &exit_query(
            "s.close < position.entry_price * 0.5",
            Some("position.bars_held >= 8"),
            None,
            10,
            IMPORT,
        ),
    );
    assert!(live.get("exit_notes").is_none(), "{live}");
    let dead = answer(
        &mut view,
        &exit_query(
            "s.close < position.entry_price * 0.5",
            Some("position.bars_held >= 9"),
            None,
            10,
            IMPORT,
        ),
    );
    assert_eq!(dead["rows"], without["rows"]);
    assert_eq!(
        notes_of(&dead),
        vec![(
            "bars_held".to_owned(),
            "exit1".to_owned(),
            "position.bars_held >= 9".to_owned()
        )]
    );
}
