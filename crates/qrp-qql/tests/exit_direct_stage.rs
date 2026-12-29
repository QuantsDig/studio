//! An exit written by hand in a query whose condition on `position.stage` can only hold at a
//! stage of 2 or more is refused (`QQL_INVALID_QUERY`): `exit_return` sells the first stage
//! (exit1) and then the Exit, so the stage is 0 or 1, and the branch would be missing without a
//! sign. The conditions read by their form (`>= 2`, `> 1`, `== 2`, the sides exchanged, `!`,
//! inside `if`/`max`/`&`/`|`, a constant that folds to 2) are refused; `>= 1`, `== 0`, `== 1`,
//! `!= 2`, `< 2`, `!(position.stage >= 2)` and a stage in an arithmetic expression are not (the
//! last is not seen). The Strategy's own texts are not read by this (a Strategy with stages is
//! refused for its own reason). Every other exit gives the value it gave: `QRP_DUMP=<dir>` writes
//! the answers, to compare a build with another.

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

fn query(exit_held: &str, exit1: Option<&str>) -> Value {
    let mut exit = json!({"declarations": IMPORT, "exit_held": exit_held, "horizon": 30});
    if let Some(exit1) = exit1 {
        exit["exit1"] = json!(exit1);
    }
    json!({
        "kind": "search",
        "period": {"from": "2024-01-02", "to": "2024-01-31"},
        "where": "s.volume >= 2000",
        "exits": {"x": exit},
        "measure": {"r": "exit_return(x)"},
        "agg": {"n": "count()", "r": "mean(r)"},
    })
}

const EXIT1: &str = "s.close >= position.entry_price * 1.02";

/// Conditions that hold at no stage of 0 or 1 (refused wherever they are written).
const BEYOND: [&str; 17] = [
    "position.stage >= 2",
    "position.stage > 1",
    "position.stage == 2",
    "2 <= position.stage",
    "1 < position.stage",
    "2 == position.stage",
    "position.stage >= 3",
    "position.stage >= 1 + 1",
    "!(position.stage < 2)",
    "!(position.stage <= 1)",
    "s.close < 1 | position.stage >= 2 & s.close > 3",
    "position.bars_held >= 5 | position.stage > 2",
    "if(position.stage >= 2, 1, 0) > 0",
    "if(position.bars_held >= 5, 1, if(position.stage >= 2, 2, 0)) > 0",
    "if(position.stage >= 2, 5, 0) + 1 > 3",
    "position.bars_held >= 5 & (position.stage == 1 | position.stage >= 2 & s.close > 0)",
    "position.stage == 0 & position.stage == 1 | position.stage > 5",
];

/// Conditions that hold at the stage 1 or later only: they can be met by the Exit held (with an
/// exit1), and by no exit1 (judged at the stage 0 alone) and no Exit without an exit1.
const FROM_THE_FIRST: [&str; 10] = [
    "position.stage >= 1",
    "position.stage > 0",
    "position.stage == 1",
    "position.stage != 0",
    "1 <= position.stage",
    "0 < position.stage",
    "!(position.stage < 1)",
    "!(position.stage == 0)",
    "s.close < 1 | position.stage == 1 & s.close > 3",
    "if(position.stage >= 1, 1, 0) > 0",
];

/// Conditions an exit1 can meet (the stage 0), and an Exit held can (0 or 1): never refused.
const MEETABLE: [&str; 14] = [
    "position.stage == 0",
    "position.stage <= 0",
    "position.stage < 1",
    "position.stage != 1",
    "0 == position.stage",
    "1 > position.stage",
    "!(position.stage >= 1)",
    "!(position.stage == 1)",
    "position.stage == 0 & s.close < position.entry_price * 0.95 | position.bars_held >= 5",
    "if(position.stage == 0, 1, 0) > 0",
    // Not seen: the stage in an arithmetic expression, or against what is not a constant.
    "position.stage + 1 >= 3",
    "position.stage >= position.lots",
    "position.bars_held >= 5",
    "s.close < position.entry_price * 0.9",
];

/// What an Exit held with an exit1 can also meet (the stage 1).
const MEETABLE_HELD: [&str; 9] = [
    "position.stage >= 1",
    "position.stage == 1",
    "position.stage != 2",
    "position.stage < 2",
    "position.stage <= 1",
    "1 >= position.stage",
    "!(position.stage >= 2)",
    "!(position.stage > 1)",
    "position.stage == 1 & s.close < position.high_since_entry * 0.97 | position.bars_held >= 5",
];

fn refused(q: &Value) -> Option<qrp_qql::QqlError> {
    compile(q).err()
}

#[test]
fn a_condition_on_a_stage_after_the_first_is_refused_in_an_exit_written_by_hand() {
    for text in BEYOND {
        // As the Exit held with and without an exit1, and as the exit1.
        for (exit_held, exit1) in [
            (text, None),
            (text, Some(EXIT1)),
            ("position.bars_held >= 5", Some(text)),
        ] {
            let error = refused(&query(exit_held, exit1))
                .unwrap_or_else(|| panic!("`{text}` is not refused"));
            assert_eq!(error.code, "QQL_INVALID_QUERY", "{text}: {}", error.message);
            assert!(
                error.message.contains("exits.x") && error.message.contains("position.stage"),
                "{text}: {}",
                error.message
            );
        }
    }
    // The message names the condition found.
    let message = compile(&query(
        "position.bars_held >= 5 | 2 <= position.stage",
        Some(EXIT1),
    ))
    .err()
    .unwrap()
    .message;
    assert!(message.contains("`position.stage >= 2`"), "{message}");
}

/// exit1 is judged at the stage 0 only (strategy.md 4.5): a condition that holds from the stage 1
/// never holds in it. An exit without an exit1 never leaves the stage 0.
#[test]
fn a_condition_on_the_stage_1_is_refused_where_the_position_is_never_at_it() {
    for text in FROM_THE_FIRST {
        let as_exit1 = refused(&query("position.bars_held >= 5", Some(text)))
            .unwrap_or_else(|| panic!("`{text}` is not refused as an exit1"));
        assert_eq!(as_exit1.code, "QQL_INVALID_QUERY", "{text}");
        assert!(as_exit1.message.contains("exit1"), "{}", as_exit1.message);
        let without_exit1 = refused(&query(text, None))
            .unwrap_or_else(|| panic!("`{text}` is not refused without an exit1"));
        assert!(
            without_exit1.message.contains("exit1 を書いていない"),
            "{}",
            without_exit1.message
        );
        // The Exit held of a rule with an exit1 meets the stage 1.
        compile(&query(text, Some(EXIT1)))
            .unwrap_or_else(|e| panic!("`{text}` as the Exit held: {} {}", e.code, e.message));
    }
}

#[test]
fn a_condition_the_exit_can_meet_is_not_refused() {
    for text in MEETABLE {
        for (exit_held, exit1) in [
            (text, None),
            (text, Some(EXIT1)),
            ("position.bars_held >= 5", Some(text)),
        ] {
            if let Err(error) = compile(&query(exit_held, exit1)) {
                panic!("`{text}` is refused: {} {}", error.code, error.message);
            }
        }
    }
    for text in MEETABLE_HELD {
        if let Err(error) = compile(&query(text, Some(EXIT1))) {
            panic!("`{text}` is refused: {} {}", error.code, error.message);
        }
    }
}

/// A track is updated each day the position is held, at the stage it is at: its condition and its
/// expression are read as the Exit held is.
#[test]
fn a_track_that_reads_a_stage_the_position_never_meets_is_refused() {
    let with = |when: &str, exit1: Option<&str>| {
        let declarations = format!("{IMPORT}\ntrack floor = max(s.low) when {when}");
        let mut exit = json!({
            "declarations": declarations,
            "exit_held": "is_known(position.track.floor) & s.close < position.track.floor | position.bars_held >= 5",
            "horizon": 30,
        });
        if let Some(exit1) = exit1 {
            exit["exit1"] = json!(exit1);
        }
        json!({
            "kind": "search",
            "period": {"from": "2024-01-02", "to": "2024-01-31"},
            "where": "s.volume >= 2000",
            "exits": {"x": exit},
            "measure": {"r": "exit_return(x)"},
            "agg": {"n": "count()", "r": "mean(r)"},
        })
    };
    let error = refused(&with("position.stage >= 2", Some(EXIT1))).expect("refused");
    assert!(error.message.contains("track floor"), "{}", error.message);
    assert!(refused(&with("position.stage >= 1", None)).is_some());
    for ok in [
        ("position.stage >= 1", Some(EXIT1)),
        ("position.stage == 0", None),
        ("position.stage == 0", Some(EXIT1)),
        (
            "position.close_high_since_entry > position.entry_price",
            None,
        ),
    ] {
        if let Err(e) = compile(&with(ok.0, ok.1)) {
            panic!("`{}` is refused: {} {}", ok.0, e.code, e.message);
        }
    }
}

fn strategy_of(exit_held: &str, exit1: Option<&str>) -> qrp_strategy::Definition {
    qrp_strategy::Definition {
        chart_reads: Vec::new(),
        exit_held: Some(exit_held.into()),
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: IMPORT.into(),
        filter: None,
        entry: "linear_score(s.volume, 1000, 2000)".into(),
        exit: String::new(),
        exit1: exit1.map(str::to_owned),
        entry_threshold: qrp_strategy::Threshold::Value(0.5),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    }
}

fn through_a_strategy(
    definition: &qrp_strategy::Definition,
) -> Result<qrp_qql::Search, qrp_qql::QqlError> {
    let query = json!({
        "kind": "search",
        "period": {"from": "2024-01-02", "to": "2024-01-31"},
        "where": "s.volume >= 2000",
        "exits": {"x": {"strategy": {"id": "x", "version": 1}, "horizon": 30}},
        "measure": {"r": "exit_return(x)"},
        "agg": {"n": "count()", "r": "mean(r)"},
    });
    qrp_qql::compile_with(&query, &qrp_dsl::expand::NoFeatures, &|_| {
        Ok(qrp_qql::portfolio::Resolved {
            source: json!({}),
            definition: definition.clone(),
        })
    })
}

/// A saved Strategy of one stage is read the same way: the branch is as dead in it, and it is
/// refused as an exit of `exit_return` (its Preview and its operation are as they were: this reads
/// the texts of an exit, nothing is saved or run).
#[test]
fn a_strategys_own_exit_is_read_as_a_written_one_is() {
    for text in BEYOND {
        let error = through_a_strategy(&strategy_of(text, Some(EXIT1)))
            .err()
            .unwrap_or_else(|| panic!("`{text}` of a Strategy is not refused"));
        assert_eq!(error.code, "QQL_INVALID_QUERY", "{text}");
        assert!(
            error.message.contains("exits.x.strategy")
                && error.message.contains("この Strategy のまま"),
            "{}",
            error.message
        );
    }
    for text in FROM_THE_FIRST {
        assert!(
            through_a_strategy(&strategy_of("position.bars_held >= 5", Some(text))).is_err(),
            "`{text}` as the exit1 of a Strategy"
        );
        assert!(
            through_a_strategy(&strategy_of(text, None)).is_err(),
            "`{text}` of a Strategy without an exit1"
        );
        through_a_strategy(&strategy_of(text, Some(EXIT1)))
            .unwrap_or_else(|e| panic!("`{text}` of a Strategy with an exit1: {}", e.message));
    }
    for text in MEETABLE {
        through_a_strategy(&strategy_of(text, Some(EXIT1)))
            .unwrap_or_else(|e| panic!("`{text}` of a Strategy: {}", e.message));
    }
}

/// The exits of the older tests and others of the same kinds: the values, direct and as a
/// Strategy's, are the same, and with `QRP_DUMP` they are written to compare builds.
#[test]
fn the_values_of_the_exits_that_are_not_refused_are_what_they_were() {
    let exits: [(&str, Option<&str>, &str); 9] = [
        ("position.bars_held >= 5", None, ""),
        (
            "s.close < position.entry_price * 0.97 | position.bars_held >= 12",
            None,
            "",
        ),
        (
            "position.stage == 1 & s.close < position.high_since_entry * 0.97 | position.bars_held >= 15",
            Some(EXIT1),
            "",
        ),
        (
            "position.stage >= 1 | position.bars_held >= 20",
            Some(EXIT1),
            "",
        ),
        (
            "position.stage == 0 & s.close < position.entry_price * 0.95 | position.stage == 1 & s.close < position.entry_price | position.bars_held >= 25",
            Some(EXIT1),
            "",
        ),
        (
            "!(position.stage >= 2) & position.bars_held >= 6",
            Some(EXIT1),
            "",
        ),
        ("position.stage != 2 & position.bars_held >= 7", None, ""),
        (
            "position.stage + 1 >= 3 | position.bars_held >= 9",
            Some(EXIT1),
            "",
        ),
        (
            "s.close < position.snap.stop | position.bars_held >= 10",
            None,
            "snapshot stop = s.close * 0.95",
        ),
    ];
    let signals = [5, 10, 18, 22, 30];
    let (_root, mut view, sessions) = world(&signals);
    let dump = std::env::var_os("QRP_DUMP").map(std::path::PathBuf::from);
    let mut answers = Vec::new();
    for (k, (exit_held, exit1, snapshots)) in exits.iter().enumerate() {
        let declarations = if snapshots.is_empty() {
            IMPORT.to_owned()
        } else {
            format!("{IMPORT}\n{snapshots}")
        };
        for &t in &signals {
            let mut exit =
                json!({"declarations": declarations, "exit_held": exit_held, "horizon": 40});
            if let Some(exit1) = exit1 {
                exit["exit1"] = json!(exit1);
            }
            let direct = json!({
                "kind": "search",
                "period": {"from": sessions[t].to_string(), "to": sessions[t].to_string()},
                "where": "s.volume >= 2000",
                "exits": {"x": exit},
                "measure": {"r": "exit_return(x)", "st": "exit_state(x)", "p": "exit_peak(x)"},
                "agg": {"n": "count()", "r": "mean(r)", "st": "mean(st)", "p": "mean(p)"},
            });
            let search =
                compile(&direct).unwrap_or_else(|e| panic!("exit {k}: {} {}", e.code, e.message));
            let a = qrp_qql::run(&mut view, None, &search).unwrap_or_else(|e| panic!("{e}"));
            // The same exit as a Strategy's own texts.
            let definition = qrp_strategy::Definition {
                chart_reads: Vec::new(),
                exit_held: Some((*exit_held).into()),
                selection: None,
                exit_signal: None,
                exit_threshold: None,
                declarations: declarations.clone(),
                filter: None,
                entry: "linear_score(s.volume, 1000, 2000)".into(),
                exit: String::new(),
                exit1: exit1.map(str::to_owned),
                entry_threshold: qrp_strategy::Threshold::Value(0.5),
                exit1_ratio: None,
                exit_more_ratios: Vec::new(),
            };
            let mut by_strategy = direct.clone();
            by_strategy["exits"] =
                json!({"x": {"strategy": {"id": "x", "version": 1}, "horizon": 40}});
            let search = qrp_qql::compile_with(&by_strategy, &qrp_dsl::expand::NoFeatures, &|_| {
                Ok(qrp_qql::portfolio::Resolved {
                    source: json!({}),
                    definition: definition.clone(),
                })
            })
            .unwrap_or_else(|e| panic!("exit {k}: {} {}", e.code, e.message));
            let b = qrp_qql::run(&mut view, None, &search).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(
                a.rows, b.rows,
                "exit {k}, signal {t}: direct and as a Strategy's"
            );
            answers.push(json!({"exit": k, "signal": t, "columns": a.columns, "rows": a.rows}));
        }
    }
    assert_eq!(answers.len(), exits.len() * signals.len());
    if let Some(dir) = dump {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("answers.json"),
            serde_json::to_string_pretty(&answers).unwrap(),
        )
        .unwrap();
    }
}

/// A `let` of the query cannot carry the stage into an exit: a `let` that reads `position` is
/// refused where it stands (the position is the Exit's alone), and the exits' texts are their own.
#[test]
fn a_let_of_the_query_does_not_carry_the_stage_into_an_exit() {
    let mut q = query("late", None);
    q["let"] = json!({"late": "position.stage >= 2"});
    let error = compile(&q).err().unwrap();
    assert_eq!(error.code, "DSL_POSITION_CONTEXT_ROLE", "{}", error.message);
}
