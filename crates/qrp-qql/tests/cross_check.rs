//! The worked examples of docs/spec/cross-check.md: the RunSpec, the small price data and the
//! answers written by hand in `docs/spec/cross-check/` are what the `instruments` path gives.
//! The answers were made by a separate, plain script (not by the engine); this test is what
//! keeps the files and the engine from drifting apart.

use std::path::{Path, PathBuf};

use qrp_data::{DataPlane, View};
use serde_json::{Value, json};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/spec/cross-check")
}

fn lines(path: &str) -> Vec<Value> {
    std::fs::read_to_string(dir().join(path))
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// The J-Quants rows of the fixture's `daily_market` and `daily_adjustment`: a day with a
/// price row takes its factor from the day's adjustment row, and a day with only an adjustment
/// row (a day whose OHLC are all NULL) is a row of NULL prices with that factor. Also the
/// master row of every such day.
fn bar_rows(
    class: &[Value],
    market: &[Value],
    adjustment: &[Value],
    code: &dyn Fn(&str) -> String,
) -> (Vec<Value>, Vec<Value>) {
    let key = |row: &Value| {
        (
            row["instrument_id"].as_str().unwrap().to_owned(),
            row["session_date"].as_str().unwrap().to_owned(),
        )
    };
    type Day<'a> = (Option<&'a Value>, Option<&'a Value>);
    let mut days: std::collections::BTreeMap<(String, String), Day> = Default::default();
    for row in market {
        days.entry(key(row)).or_default().0 = Some(row);
    }
    for row in adjustment {
        days.entry(key(row)).or_default().1 = Some(row);
    }
    let (mut bars, mut master) = (Vec::new(), Vec::new());
    for ((id, date), (price, factor)) in days {
        let factor = factor
            .unwrap_or_else(|| panic!("daily_adjustment has no row for {id} {date}"))
            ["adjustment_factor"]
            .clone();
        let class = class.iter().find(|c| c["instrument_id"] == id).unwrap();
        let null = Value::Null;
        let field = |name: &str| price.map_or(&null, |row| &row[name]).clone();
        bars.push(json!({
            "Date": date, "Code": code(&id),
            "O": field("open"), "H": field("high"), "L": field("low"), "C": field("close"),
            "Vo": field("volume"), "AdjFactor": factor,
        }));
        master.push(json!({
            "Date": date, "Code": code(&id), "CoName": class["name"],
            "S33": class["sector33_code"], "S33Nm": class["sector33_name"],
            "Mkt": class["market_code"], "ProdCat": class["product_category"],
        }));
    }
    (bars, master)
}

#[test]
fn a_day_with_only_an_adjustment_row_is_a_row_of_null_prices_with_its_factor() {
    let class = vec![json!({
        "instrument_id": "JP_1", "code": "10010", "name": "n", "sector33_code": "1",
        "sector33_name": "s", "market_code": "111", "product_category": "p",
    })];
    let market = vec![json!({
        "instrument_id": "JP_1", "session_date": "2024-06-03",
        "open": 1.0, "high": 2.0, "low": 0.5, "close": 1.5, "volume": 10.0,
    })];
    let adjustment = vec![
        json!({"instrument_id": "JP_1", "session_date": "2024-06-03", "adjustment_factor": 1.0}),
        json!({"instrument_id": "JP_1", "session_date": "2024-06-04", "adjustment_factor": 0.5}),
    ];
    let (bars, master) = bar_rows(&class, &market, &adjustment, &|_| "10010".into());
    assert_eq!((bars.len(), master.len()), (2, 2));
    assert_eq!(
        (bars[0]["C"].clone(), bars[0]["AdjFactor"].clone()),
        (json!(1.5), json!(1.0))
    );
    assert_eq!(bars[1]["Date"], "2024-06-04");
    assert!(bars[1]["O"].is_null() && bars[1]["Vo"].is_null());
    assert_eq!(bars[1]["AdjFactor"], 0.5);
}

/// The fixture's relations, put into the form the Data Plane ingests. Example 4 also has the
/// 上場廃止の通知 of `fixture/delisting_notices.ndjson` and example 5 the 監理銘柄 of
/// `fixture/supervision_events.ndjson` (with them the others' answers would change).
fn view(example: &str) -> (tempfile::TempDir, View) {
    let class = lines("fixture/classification.ndjson");
    let code = |id: &str| {
        class.iter().find(|c| c["instrument_id"] == id).unwrap()["code"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (bars, master) = bar_rows(
        &class,
        &lines("fixture/daily_market.ndjson"),
        &lines("fixture/daily_adjustment.ndjson"),
        &code,
    );
    let calendar = lines("fixture/calendar.ndjson");
    let rows: Vec<Value> = calendar
        .iter()
        .map(|c| json!({"Date": c["session_date"], "HolDiv": c["division"].to_string()}))
        .collect();
    let date =
        |at: usize| qrp_data::Date::parse(calendar[at]["session_date"].as_str().unwrap()).unwrap();
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_calendar(
            json!({ "data": rows }).to_string().as_bytes(),
            date(0),
            date(calendar.len() - 1),
        )
        .unwrap();
    ingest
        .add_daily_bars(json!({ "data": bars }).to_string().as_bytes())
        .unwrap();
    ingest
        .add_master(json!({ "data": master }).to_string().as_bytes())
        .unwrap();
    if example.starts_with("4-") {
        add_notices(&mut ingest, &calendar, &class);
    }
    if example.starts_with("5-") {
        add_supervision(&mut ingest, &calendar, &class);
    }
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    (root, view)
}

/// The notices of the fixture, ingested the way the Data Plane takes them: a decision day
/// (`announced_on`) from the 指定履歴 and a delisting day from the 上場廃止銘柄一覧; the
/// notice is usable from the session after the decision day, which is the fixture's
/// `usable_from`.
fn add_notices(ingest: &mut qrp_data::Ingest<'_>, calendar: &[Value], class: &[Value]) {
    use qrp_data::{Date, Delisted, Designation, Supervision};
    let sessions: Vec<Date> = calendar
        .iter()
        .filter(|c| c["division"] == 1)
        .map(|c| Date::parse(c["session_date"].as_str().unwrap()).unwrap())
        .collect();
    let next = move |d: Date| *sessions.iter().find(|s| **s > d).unwrap_or(&Date(d.0 + 1));
    let day = |row: &Value, key: &str| Date::parse(row[key].as_str().unwrap()).unwrap();
    for row in lines("fixture/delisting_notices.ndjson") {
        let id = row["instrument_id"].as_str().unwrap();
        let class = class.iter().find(|c| c["instrument_id"] == id).unwrap();
        let code = class["code"].as_str().unwrap()[..4].to_owned();
        let delisted = day(&row, "delisting_date");
        let last = calendar.last().unwrap();
        ingest
            .add_delisting(
                Date::parse(last["session_date"].as_str().unwrap()).unwrap(),
                Some(&[Delisted {
                    date: delisted,
                    name: "x".into(),
                    code: code.clone(),
                    market: "プライム".into(),
                    reason: "上場維持基準への不適合".into(),
                }]),
                Some(&[Supervision {
                    date: day(&row, "announced_on"),
                    name: "x".into(),
                    code,
                    market: "プライム".into(),
                    released: None,
                    designation: Designation::DelistingDecided,
                    note: String::new(),
                }]),
                &next,
            )
            .unwrap();
    }
}

/// The 監理銘柄 of the fixture, ingested the way the Data Plane takes them: a designation
/// (`event` 0) with its release (`event` 2, if the fixture has one) from the 指定履歴; each is
/// usable from the session after its day, which is the fixture's `usable_from`.
fn add_supervision(ingest: &mut qrp_data::Ingest<'_>, calendar: &[Value], class: &[Value]) {
    use qrp_data::{Date, Designation, Supervision};
    let sessions: Vec<Date> = calendar
        .iter()
        .filter(|c| c["division"] == 1)
        .map(|c| Date::parse(c["session_date"].as_str().unwrap()).unwrap())
        .collect();
    let next = move |d: Date| *sessions.iter().find(|s| **s > d).unwrap_or(&Date(d.0 + 1));
    let day = |row: &Value| Date::parse(row["event_date"].as_str().unwrap()).unwrap();
    let rows = lines("fixture/supervision_events.ndjson");
    let mut history = Vec::new();
    for row in rows.iter().filter(|r| r["event"] == 0) {
        let id = row["instrument_id"].as_str().unwrap();
        let class = class.iter().find(|c| c["instrument_id"] == id).unwrap();
        history.push(Supervision {
            date: day(row),
            name: "x".into(),
            code: class["code"].as_str().unwrap()[..4].to_owned(),
            market: "プライム".into(),
            released: rows
                .iter()
                .find(|r| r["event"] == 2 && r["instrument_id"] == id)
                .map(day),
            designation: Designation::SupervisionConfirming,
            note: String::new(),
        });
    }
    let last = calendar.last().unwrap();
    ingest
        .add_delisting(
            Date::parse(last["session_date"].as_str().unwrap()).unwrap(),
            Some(&[]),
            Some(&history),
            &next,
        )
        .unwrap();
}

fn threshold_value(spec: &Value) -> f64 {
    qrp_qql::cross_check::threshold_value(spec).unwrap()
}

#[test]
fn a_threshold_that_names_a_parameter_is_resolved_from_the_runspec() {
    let with = |threshold: Value, parameters: Value, declarations: &str| {
        json!({
            "settings": {"parameters": parameters},
            "definition": {
                "declarations": declarations, "filter": null,
                "entry": "linear_score(s.close, 0, 1)", "selection": null,
                "exit": "s.close < 0", "exit1": null, "exit_signal": null,
                "exit_threshold": null, "entry_threshold": threshold,
            },
        })
    };
    let declared = "$th: 0.7\nimport primary jquants.equity.daily as s";
    let plain = "import primary jquants.equity.daily as s";
    assert_eq!(threshold_value(&with(json!(0.5), json!({}), plain)), 0.5);
    // The RunSpec's value wins; without one, the declared default.
    let named = json!("$th");
    assert_eq!(
        threshold_value(&with(named.clone(), json!({"th": 0.4}), declared)),
        0.4
    );
    assert_eq!(threshold_value(&with(named, json!({}), declared)), 0.7);
}

/// The days on which each instrument was lit and the trades, the way `trades/v1` and
/// `entry_lit/v1` define them: the library's emit over the whole view.
fn follow(view: &mut View, spec: &Value) -> (Vec<(String, String)>, Vec<Value>) {
    let emitted = qrp_qql::cross_check::emit(view, spec, None).unwrap();
    assert_eq!(emitted.skipped, vec![], "every instrument is traced");
    let mut lit: Vec<(String, String)> = emitted
        .days
        .iter()
        .flat_map(|(date, _, ids)| ids.iter().map(move |id| (date.clone(), id.clone())))
        .collect();
    lit.sort();
    (lit, emitted.trades)
}

#[test]
fn the_engine_gives_the_answers_written_by_hand_for_the_runspecs() {
    for name in [
        "1-flat-exit",
        "2-feature-call",
        "3-if",
        "4-delisting-notice",
        "5-supervision",
    ] {
        let (_root, mut view) = view(name);
        if name.starts_with("5-") {
            // The Data Plane makes the fixture's rows: usable from `usable_from`, not before.
            let rows = lines("fixture/supervision_events.ndjson");
            let at = |event: u64| {
                let row = rows.iter().find(|r| r["event"] == event).unwrap();
                qrp_data::Date::parse(row["usable_from"].as_str().unwrap())
                    .unwrap()
                    .0
            };
            let (from, to) = (at(0), at(2));
            let gate = qrp_data::SupervisionGate::new(&view, &["JP_1301"]);
            assert!(
                !gate.supervised(0, from - 1) && gate.supervised(0, from),
                "usable_from of the designation"
            );
            assert!(
                gate.supervised(0, to - 1) && !gate.supervised(0, to),
                "usable_from of the release"
            );
        }
        if name.starts_with("4-") {
            // The Data Plane makes the fixture's row: usable from `usable_from`, not before.
            let row = &lines("fixture/delisting_notices.ndjson")[0];
            let from = qrp_data::Date::parse(row["usable_from"].as_str().unwrap())
                .unwrap()
                .0;
            let gate = qrp_data::DelistingGate::new(&view, &["JP_1301"]);
            assert!(
                !gate.usable(0, from - 1) && gate.usable(0, from),
                "usable_from"
            );
            let notice = gate.usable_notice(0, from).unwrap();
            assert_eq!(
                notice.delisting_date.map(|d| qrp_data::Date(d).to_string()),
                row["delisting_date"].as_str().map(str::to_owned)
            );
        }
        let spec: Value = serde_json::from_str(
            &std::fs::read_to_string(dir().join(format!("runspec/{name}.json"))).unwrap(),
        )
        .unwrap();
        let (lit, trades) = follow(&mut view, &spec);
        let expected_lit: Vec<(String, String)> =
            lines(&format!("expected/{name}.entry_lit.ndjson"))
                .iter()
                .skip(1)
                .flat_map(|row| {
                    let date = row["date"].as_str().unwrap().to_owned();
                    row["lit"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(move |i| (date.clone(), i.as_str().unwrap().to_owned()))
                        .collect::<Vec<_>>()
                })
                .collect();
        assert_eq!(lit, expected_lit, "{name}: the lit days");
        assert_eq!(
            trades,
            lines(&format!("expected/{name}.trades.ndjson")),
            "{name}: the trades"
        );
    }
}

/// The rows of an exported file as sets of (key, row), a row without the columns the fixture
/// does not have (null in the export: the fixture leaves them out).
fn exported(dir: &Path, name: &str, fixture: &[Value]) -> Vec<Value> {
    let text = std::fs::read_to_string(dir.join(name)).unwrap();
    let mut rows: Vec<Value> = text
        .lines()
        .map(|l| {
            let mut row: Value = serde_json::from_str(l).unwrap();
            let map = row.as_object_mut().unwrap();
            map.retain(|key, value| {
                !value.is_null() || fixture.iter().any(|f| f.get(key).is_some())
            });
            let fixture_keys: Vec<&String> = fixture
                .first()
                .map(|f| f.as_object().unwrap().keys().collect())
                .unwrap_or_default();
            map.retain(|key, _| fixture_keys.contains(&key));
            row
        })
        .collect();
    rows.sort_by_key(|row| row.to_string());
    rows
}

#[test]
fn the_export_gives_back_the_rows_of_the_fixture() {
    // Example 1 has the price side only; 4 adds the notices, 5 the supervision events.
    for (name, extra) in [
        ("1-flat-exit", None),
        ("4-delisting-notice", Some("delisting_notices")),
        ("5-supervision", Some("supervision_events")),
    ] {
        let (_root, view) = view(name);
        let out = tempfile::tempdir().unwrap();
        let dir = out.path().join("lake");
        let last = qrp_data::Date::parse("2024-06-24").unwrap();
        let counts = qrp_data::export::export_cross_check(&view, None, last, &dir).unwrap();
        let mut relations = vec![
            "daily_market",
            "daily_adjustment",
            "calendar",
            "classification",
        ];
        relations.extend(extra);
        for relation in relations {
            let mut fixture = lines(&format!("fixture/{relation}.ndjson"));
            let file = format!("{relation}.ndjson");
            let mut got = exported(&dir, &file, &fixture);
            if relation == "delisting_notices" {
                // The ingest here gives the notice a reason; the fixture leaves it null.
                for row in got.iter_mut() {
                    row["reason"] = Value::Null;
                }
            }
            if relation == "classification" {
                // The ingest here makes a master row for every day, so the Data Plane keeps a
                // row per day; the export has the same text every day. Compare without the
                // date and once per instrument.
                for row in fixture.iter_mut().chain(got.iter_mut()) {
                    row.as_object_mut().unwrap().remove("effective_from");
                }
                got.dedup();
            }
            fixture.sort_by_key(|row| row.to_string());
            assert_eq!(got, fixture, "{name}: {relation}");
        }
        // The relations the example does not use are empty files, and the notice is there.
        assert_eq!(
            counts.delisting_notices,
            u64::from(extra == Some("delisting_notices"))
        );
        assert_eq!(
            counts.supervision_events,
            2 * u64::from(extra == Some("supervision_events"))
        );
        assert!(
            std::fs::read_to_string(dir.join("README.txt"))
                .unwrap()
                .starts_with(qrp_data::export::NOTICE)
        );
        // A second export into the same directory is refused.
        let again = qrp_data::export::export_cross_check(&view, None, last, &dir);
        assert_eq!(again.unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
    }
}

#[test]
fn the_written_outputs_diff_to_nothing_against_the_hand_answers_and_a_change_shows() {
    let (_root, mut view) = view("1-flat-exit");
    let spec: Value = serde_json::from_str(
        &std::fs::read_to_string(dir().join("runspec/1-flat-exit.json")).unwrap(),
    )
    .unwrap();
    let emitted = qrp_qql::cross_check::emit(&mut view, &spec, None).unwrap();
    let out = tempfile::tempdir().unwrap();
    let engine = out.path().join("engine");
    emitted.write(&engine).unwrap();
    // The hand answers under the file names the diff reads.
    let checker = out.path().join("checker");
    std::fs::create_dir(&checker).unwrap();
    for (from, to) in [
        ("1-flat-exit.entry_lit.ndjson", "entry_lit.ndjson"),
        ("1-flat-exit.trades.ndjson", "trades.ndjson"),
    ] {
        std::fs::copy(dir().join("expected").join(from), checker.join(to)).unwrap();
    }
    let same = qrp_qql::cross_check::diff(&checker, &engine, 5).unwrap();
    assert_eq!(same["entry_lit"]["only_checker"], 0, "{same}");
    assert_eq!(same["entry_lit"]["only_engine"], 0, "{same}");
    assert_eq!(same["trades"]["only_checker"], 0, "{same}");
    assert_eq!(same["trades"]["only_engine"], 0, "{same}");
    assert_eq!(same["trades"]["different"], 0, "{same}");
    assert!(same["entry_lit"]["engine"].as_u64().unwrap() > 0);

    // A checker that missed a lit day, and one trade sold a day later.
    let altered = out.path().join("altered");
    std::fs::create_dir(&altered).unwrap();
    let lit = std::fs::read_to_string(checker.join("entry_lit.ndjson")).unwrap();
    let mut lines: Vec<Value> = lit
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let day = lines
        .iter_mut()
        .skip(1)
        .find(|row| !row["lit"].as_array().unwrap().is_empty())
        .unwrap();
    let dropped = day["lit"].as_array_mut().unwrap().remove(0);
    let text: Vec<String> = lines.iter().map(Value::to_string).collect();
    std::fs::write(altered.join("entry_lit.ndjson"), text.join("\n") + "\n").unwrap();
    let trades = std::fs::read_to_string(checker.join("trades.ndjson")).unwrap();
    let mut rows: Vec<Value> = trades
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    rows[0]["sells"][0]["date"] = json!("2099-01-01");
    let text: Vec<String> = rows.iter().map(Value::to_string).collect();
    std::fs::write(altered.join("trades.ndjson"), text.join("\n") + "\n").unwrap();
    let found = qrp_qql::cross_check::diff(&altered, &engine, 5).unwrap();
    assert_eq!(found["entry_lit"]["only_engine"], 1, "{found}");
    assert_eq!(
        found["entry_lit"]["first_only_engine"][0]["instrument_id"],
        dropped
    );
    assert_eq!(found["trades"]["different"], 1, "{found}");
}

/// One pass over every instrument gives each instrument's days and trades as a trace of it
/// alone does, also where the Filter reads the cross-section (`rank`), which a trace of each
/// instrument evaluates over all of them again.
#[test]
fn one_pass_over_every_instrument_gives_what_a_trace_of_each_gives() {
    let dir = tempfile::tempdir().unwrap();
    qrp_data::synthetic::write(dir.path()).unwrap();
    let mut view = DataPlane::new(dir.path()).open_view().unwrap();
    let ids: Vec<String> = view.instrument_ids().map(str::to_owned).collect();
    assert!(ids.len() >= 20, "{}", ids.len());
    let last = {
        let c = view.daily_market_coverage().unwrap();
        (c.first.to_string(), c.last.to_string())
    };
    let spec = json!({
        "format": "runspec/v1", "strategy": {"id": "x1", "version": 1}, "build_id": "t",
        "settings": {"from": last.0, "to": last.1, "markets": null, "parameters": {}},
        "definition": {
            "declarations": "import primary jquants.equity.daily as s",
            "filter": "rank(s.close / rolling_mean(s.close, 10)) < 0.4",
            "entry": "", "exit": "s.close > rolling_mean(s.close, 10) * 1.02",
            "entry_threshold": 1.0,
        },
    });
    let all = qrp_qql::cross_check::emit(&mut view, &spec, None).unwrap();
    assert!(
        all.days.iter().any(|(_, _, lit)| !lit.is_empty()),
        "something is lit"
    );
    assert!(!all.trades.is_empty(), "something is bought");
    // The trace of each instrument alone (the way the cross-check was first made): the same
    // lit days and the same trades.
    let definition = qrp_qql::cross_check::definition(&spec).unwrap();
    let query = json!({
        "kind": "instruments", "strategy": {"id": "x1", "version": 1}, "parameters": {},
        "period": {"from": last.0, "to": last.1},
        "commission_rate": 0.0, "slippage_bps": 0.0, "top": 100,
    });
    let source = json!({
        "script": qrp_strategy::script::lift(&definition),
    });
    let instruments = qrp_qql::instruments::compile(&query, &|_: &Value| {
        Ok(qrp_qql::portfolio::Resolved {
            source: source.clone(),
            definition: definition.clone(),
        })
    })
    .unwrap();
    let mut by_trace_lit: Vec<(String, String)> = Vec::new();
    let mut by_trace_trades: Vec<(String, String, usize, bool)> = Vec::new();
    for id in &ids {
        let Ok(traced) = qrp_qql::instruments::trace(&mut view, &instruments, id) else {
            continue;
        };
        let days = &traced["days"];
        for (k, date) in days["date"].as_array().unwrap().iter().enumerate() {
            if days["qualified"][k] == json!(true)
                && days["condition"][k] == json!(true)
                && days["signal"][k].as_f64().is_some_and(|s| s >= 1.0)
            {
                by_trace_lit.push((date.as_str().unwrap().to_owned(), id.clone()));
            }
        }
        for t in traced["trades"].as_array().unwrap() {
            let sells = t["sells"].as_array().unwrap();
            by_trace_trades.push((
                id.clone(),
                t["buy_date"].as_str().unwrap().to_owned(),
                sells.len(),
                !sells.iter().any(|s| s["all"] == json!(true)),
            ));
        }
    }
    by_trace_lit.sort();
    by_trace_trades.sort();
    let mut one_pass_lit: Vec<(String, String)> = all
        .days
        .iter()
        .flat_map(|(date, _, lit)| lit.iter().map(move |id| (date.clone(), id.clone())))
        .collect();
    one_pass_lit.sort();
    assert_eq!(one_pass_lit, by_trace_lit);
    let one_pass_trades: Vec<(String, String, usize, bool)> = all
        .trades
        .iter()
        .map(|t| {
            (
                t["instrument_id"].as_str().unwrap().to_owned(),
                t["buy_date"].as_str().unwrap().to_owned(),
                t["sells"].as_array().unwrap().len(),
                t["open"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(one_pass_trades, by_trace_trades);
    // A subset is the same rows for those instruments, with their own population count.
    let some: Vec<String> = ids.iter().take(7).cloned().collect();
    let part = qrp_qql::cross_check::emit(&mut view, &spec, Some(&some)).unwrap();
    let rows_of = |emitted: &qrp_qql::cross_check::Emitted| -> Vec<Value> {
        emitted
            .trades
            .iter()
            .filter(|t| some.iter().any(|id| t["instrument_id"] == json!(id)))
            .cloned()
            .collect()
    };
    assert_eq!(part.trades, rows_of(&all));
    for ((date, count, lit), (d2, c2, l2)) in all.days.iter().zip(&part.days) {
        assert_eq!(date, d2);
        let mine: Vec<&String> = lit.iter().filter(|id| some.contains(id)).collect();
        assert_eq!(mine, l2.iter().collect::<Vec<_>>(), "{date}");
        assert!(c2 <= count && *c2 <= some.len() as u64, "{date}");
    }
}
