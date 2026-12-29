//! `portfolio` over a small Data Plane: one window per month, each window's run the
//! Preview of its days from its cash, the distributions over the windows, and where the
//! runs of two cashes first part.

use qrp_data::{DataPlane, Date, View};
use qrp_dsl::Settings;
use qrp_engine::{AddBuy, Costs, Decimal};
use qrp_qql::QqlError;
use qrp_qql::portfolio::{Resolved, compile, run, run_with_series};
use qrp_strategy::script::{Call, add_condition, drop_condition, lift, lower};
use qrp_strategy::{Definition, PreviewRequest, Threshold, preview};
use serde_json::{Value, json};
use tempfile::TempDir;

#[path = "../../qrp-strategy/tests/common/exprgen.rs"]
mod exprgen;

const CODES: [&str; 6] = ["13010", "13020", "13030", "13040", "13050", "13060"];

fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

/// Weekdays 2024-01-01..=2024-08-30, a deterministic price path per instrument.
fn world() -> (TempDir, View, Vec<Date>) {
    world_ended(None)
}

/// `ended`: an instrument (index in `CODES`) and the last session index with a price row.
fn world_ended(ended: Option<(usize, usize)>) -> (TempDir, View, Vec<Date>) {
    let mut calendar = Vec::new();
    let mut d = day("2024-01-01");
    while d <= day("2024-08-30") {
        calendar.push((d, u8::from((d.0 + 3).rem_euclid(7) < 5)));
        d = d.next();
    }
    let sessions: Vec<Date> = calendar
        .iter()
        .filter(|(_, s)| *s == 1)
        .map(|(d, _)| *d)
        .collect();
    let mut bars = Vec::new();
    let mut master = Vec::new();
    let mut valuation = Vec::new();
    for (k, code) in CODES.iter().enumerate() {
        for (t, date) in sessions.iter().enumerate() {
            if ended.is_some_and(|(e, last)| e == k && t > last) {
                continue;
            }
            let x = (t as f64 * (0.37 + k as f64 * 0.11)).sin() * 8.0 + (t * (k + 1)) as f64 * 0.05;
            let close = 100.0 * (k + 1) as f64 + x;
            let open = close * (1.0 + 0.003 * ((t + k) % 5) as f64 - 0.006);
            bars.push(json!({
                "Date": date.to_string(), "Code": code,
                "O": open, "H": open.max(close), "L": open.min(close), "C": close,
                "Vo": 1000.0, "AdjFactor": 1.0,
            }));
            master.push(json!({
                "Date": date.to_string(), "Code": code, "CoName": "x",
                "S33": "0050", "S33Nm": "x", "Mkt": "0111", "ProdCat": "011",
            }));
            valuation.push(json!({
                "Date": date.to_string(), "Code": code, "MktCap": close * 1000.0 * (k + 1) as f64,
            }));
        }
    }
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let rows: Vec<Value> = calendar
        .iter()
        .map(|(d, s)| json!({"Date": d.to_string(), "HolDiv": s.to_string()}))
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
    ingest
        .add_valuation(json!({ "data": valuation }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    (root, view, sessions)
}

const SETTINGS: Settings = Settings {
    target_gross_budget_jpy: 1_000_000,
    minimum_purchasable_lots: 1,
};

fn definition() -> Definition {
    Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: "$w:3\nimport primary jquants.equity.daily as s".into(),
        filter: None,
        entry: "linear_score(rolling_mean(s.close, $w) - s.close, -4, 4)".into(),
        exit: "s.close < position.entry_price * 0.97 | position.bars_held >= 6".into(),
        exit1: None,
        entry_threshold: Threshold::Value(0.6),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    }
}

/// `definition()` with an exit1 (the first stage sells at 1% over the entry price).
fn x() -> Definition {
    Definition {
        exit1: Some("s.close >= position.entry_price * 1.01".into()),
        ..definition()
    }
}

/// A definition resolved as the Service does: its source (a script) beside the definition it
/// lowers to.
fn resolved(d: Definition) -> Resolved {
    let source = json!({"script": lift(&d)});
    // The definition is what the script lowers to (a position-reading Exit is the held-only
    // column there).
    let script = source["script"].as_str().expect("a script").to_owned();
    let definition = lower(&script).expect("a script that lowers").definition();
    Resolved { source, definition }
}

/// A `{"definition": {script, ...}}` strategy lowered.
fn parsed(d: &Value) -> Resolved {
    let lowered = lower(d["script"].as_str().expect("a script")).expect("a script that lowers");
    Resolved {
        source: d.clone(),
        definition: lowered.definition(),
    }
}

/// An axis of `patches`, its options in the order given (labels sort as they are numbered).
fn patches(name: &str, field: &str, values: &[Value]) -> Value {
    let patches: serde_json::Map<String, Value> = values
        .iter()
        .enumerate()
        .map(|(k, v)| (format!("{field}{k:02}"), json!({ field: v })))
        .collect();
    json!({"name": name, "patches": patches})
}

fn cashes(values: &[i64]) -> Value {
    patches(
        "cash",
        "initial_cash",
        &values.iter().map(|v| json!(v)).collect::<Vec<_>>(),
    )
}

fn limits(values: &[i64]) -> Value {
    patches(
        "limit",
        "max_positions",
        &values.iter().map(|v| json!(v)).collect::<Vec<_>>(),
    )
}

fn values(name: &str, values: Value) -> Value {
    json!({"name": name, "parameter": name, "values": values})
}

fn resolve(strategy: &Value) -> Result<Resolved, QqlError> {
    if let Some(definition) = strategy.get("definition") {
        return Ok(parsed(definition));
    }
    match strategy["id"].as_str() {
        Some("s") => Ok(resolved(definition())),
        // Its own minimum lots (a run's field of the source, not the definition's).
        Some("l") => {
            let mut own = resolved(Definition {
                exit_signal: None,
                exit_threshold: None,
                ..definition()
            });
            own.source["minimum_purchasable_lots"] = json!(3);
            Ok(own)
        }
        // An exit1 that sells at 1% over the entry.
        Some("first-stage") => Ok(resolved(x())),
        // The same, with the first stage selling 30%.
        Some("first-stage-30") => Ok(resolved(Definition {
            exit1_ratio: Some(0.3),
            ..x()
        })),
        // A Number parameter beside the Int one.
        Some("f") => Ok(resolved(Definition {
            exit_signal: None,
            exit_threshold: None,
            declarations: "$w:3\n$stop:0.97\nimport primary jquants.equity.daily as s".into(),
            exit: "s.close < position.entry_price * $stop | position.bars_held >= 6".into(),
            ..definition()
        })),
        // The same, restricted to the Prime (the fixture's every instrument) or the Standard
        // market (none).
        Some(id @ ("prime" | "standard")) => Ok(resolved(Definition {
            declarations: format!(
                "$w:3\nimport primary jquants.equity.daily as s markets {}",
                if id == "prime" { 111 } else { 112 }
            ),
            ..definition()
        })),
        _ => Err(QqlError::new("STRATEGY_NOT_FOUND", "no such version")),
    }
}

/// The query without the run's holding limit (the Strategy has none).
fn raw_query(extra: Value) -> Value {
    let mut q = json!({
        "kind": "portfolio",
        "strategy": {"id": "s", "version": 1},
        "parameters": {"w": 3},
        "period": {"from": "2024-01-08", "to": "2024-08-30"},
        "windows": {"sessions": 40},
        "initial_cash": 1000000,
        "vary": [cashes(&[1000000, 30000])],
        "commission_rate": 0.0,
        "slippage_bps": 0.0,
    });
    for (k, v) in extra.as_object().unwrap() {
        q[k] = v.clone();
    }
    q
}

fn query(extra: Value) -> Value {
    let mut q = raw_query(extra);
    // The Strategy holds no limit: a query that does not vary the run's limit holds up to 3.
    let varies = q["vary"].as_array().is_some_and(|axes| {
        axes.iter().any(|axis| {
            axis["patches"].as_object().is_some_and(|options| {
                options.values().any(|p| {
                    ["max_positions", "add_buy", "reserve_ratio"]
                        .iter()
                        .any(|key| p.get(*key).is_some())
                })
            })
        })
    });
    if !varies {
        let axis = json!({"name": "slots", "patches": {"slots": {"max_positions": 3}}});
        match q["vary"].as_array_mut() {
            Some(axes) => axes.push(axis),
            None => q["vary"] = json!([axis]),
        }
        // A baseline names a label of every axis that is not averaged.
        if let Some(baseline) = q["baseline"].as_object_mut() {
            baseline.insert("slots".into(), json!("slots"));
        }
    }
    q
}

/// Runs that differ only in their cash have the same script: one copy of it, not one per run.
#[test]
fn runs_with_one_script_share_the_text() {
    let portfolio = compile(&query(json!({})), &resolve).unwrap();
    assert_eq!(portfolio.runs.len(), 2);
    let (a, b) = (&portfolio.runs[0], &portfolio.runs[1]);
    let (a, b) = (
        a.script.as_ref().expect("a script"),
        b.script.as_ref().unwrap(),
    );
    assert!(std::sync::Arc::ptr_eq(a, b));
}

/// The benchmarks follow the Strategy's markets: the fixture's instruments are all Prime, so a
/// restriction to Prime changes nothing and one to Standard leaves no member to average.
#[test]
fn the_benchmarks_follow_the_strategys_markets() {
    let mean_of = |id: &str| {
        let (_root, mut view, _) = world();
        let portfolio = compile(
            &query(json!({"strategy": {"id": id, "version": 1}})),
            &resolve,
        )
        .unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let out = run(
            &mut view,
            Some(&SETTINGS),
            &portfolio,
            &scratch.path().join("run"),
        )
        .unwrap();
        out["benchmarks"]["mkt_capw_return"]["mean"]
            .as_f64()
            .unwrap()
    };
    let all = mean_of("s");
    assert_ne!(all, 0.0);
    assert_eq!(mean_of("prime"), all);
    assert_eq!(mean_of("standard"), 0.0);
}

/// A window's benchmark return starts where the account can: it decides on the window's first
/// day and buys at the next open, so the index is taken from that open (the overnight of the
/// next session is not the account's to earn), to the window's last close.
#[test]
fn a_windows_benchmark_starts_at_the_next_open() {
    let (_root, mut view, sessions) = world();
    let portfolio = compile(&query(json!({})), &resolve).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap();
    let levels =
        qrp_qql::benchmark::levels(&mut view, Some(&SETTINGS), qrp_dsl::Restriction::ALL).unwrap();
    let rows = out["rows"].as_array().unwrap();
    let (mut from_open, mut from_close) = (Vec::new(), Vec::new());
    for row in rows {
        let at = |key: &str| {
            sessions
                .iter()
                .position(|d| d.to_string() == row[key].as_str().unwrap())
                .unwrap()
        };
        let (start, end) = (at("from"), at("to"));
        let b = qrp_qql::benchmark::Benchmark::MarketCapw;
        from_open.push(levels.ret_open(b, start, end - start));
        from_close.push(levels.ret(b, start, end - start));
    }
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let reported = out["benchmarks"]["mkt_capw_return"]["mean"]
        .as_f64()
        .unwrap();
    assert!((reported - mean(&from_open)).abs() < 1e-12, "{reported}");
    assert!(
        (reported - mean(&from_close)).abs() > 1e-9,
        "the fixture's overnight moves"
    );
}

/// A window of one session has no span for the benchmark: unknown, not the overnight of the
/// session after it.
#[test]
fn a_one_session_window_has_no_benchmark_return() {
    let (_root, mut view, _sessions) = world();
    let portfolio = compile(&query(json!({"windows": {"sessions": 1}})), &resolve).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap();
    assert!(out["windows"].as_u64().unwrap() > 0, "{out}");
    for name in ["mkt_capw_return", "budget_capw_return"] {
        assert_eq!(
            out["benchmarks"][name]["count"].as_u64(),
            Some(0),
            "{name}: {}",
            out["benchmarks"][name]
        );
    }
}

#[test]
fn every_window_is_the_preview_of_its_days() {
    let (_root, mut view, sessions) = world();
    let portfolio = compile(&query(json!({"compare": true})), &resolve).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap();
    // One window per month whose first session is in the period and whose 40 sessions end
    // in it: February to July (January's first session is before the period).
    let rows = out["rows"].as_array().unwrap();
    let starts: Vec<&str> = rows.iter().map(|r| r["from"].as_str().unwrap()).collect();
    assert_eq!(
        starts,
        [
            "2024-02-01",
            "2024-03-01",
            "2024-04-01",
            "2024-05-01",
            "2024-06-03",
            "2024-07-01"
        ]
    );
    assert_eq!(out["windows"], 6);
    for row in rows {
        let from = day(row["from"].as_str().unwrap());
        let to = day(row["to"].as_str().unwrap());
        let span = sessions.iter().filter(|d| **d >= from && **d <= to).count();
        assert_eq!(span, 40);
        for (c, cash) in ["1000000", "30000"].iter().enumerate() {
            let area = tempfile::tempdir().unwrap();
            let expected = preview(
                &view,
                &lowered_of(&definition()),
                &[("w", qrp_dsl::ParamValue::Int(3))],
                &PreviewRequest {
                    holding: qrp_strategy::Holding {
                        max_positions: Some(3),
                        ..Default::default()
                    },
                    from,
                    to,
                    initial_cash: cash.parse::<Decimal>().unwrap(),
                    costs: Costs {
                        commission_rate: 0.0,
                        slippage_bps: 0.0,
                        withholding_tax: false,
                    },
                    settings: SETTINGS,
                    sizing: qrp_strategy::providers::TACHIBANA,
                    provider: qrp_strategy::providers::Provider::Rate,
                    record_volume: false,
                },
                area.path(),
                |_| std::ops::ControlFlow::Continue(()),
            )
            .unwrap();
            assert_eq!(
                row["runs"][c]["total_return"].as_f64().unwrap(),
                expected.result.total_return,
                "{from} {cash}"
            );
            assert_eq!(row["runs"][c]["fills"], expected.counts.fills);
            let run = &row["runs"][c];
            assert_eq!(
                run["buys"].as_u64().unwrap() + run["sells"].as_u64().unwrap(),
                expected.counts.fills
            );
            assert!(run["trades"].as_u64().unwrap() <= run["sells"].as_u64().unwrap());
        }
    }
    // The distribution is over the windows' returns.
    let returns: Vec<f64> = rows
        .iter()
        .map(|r| r["runs"][0]["total_return"].as_f64().unwrap())
        .collect();
    let mut sorted = returns.clone();
    sorted.sort_by(f64::total_cmp);
    assert_eq!(out["runs"][0]["total_return"]["count"], 6);
    assert_eq!(
        out["runs"][0]["total_return"]["median"],
        (sorted[2] + sorted[3]) / 2.0
    );
    assert_eq!(out["runs"][0]["total_return"]["min"], sorted[0]);
    assert_eq!(out["runs"][1]["initial_cash"], "30000");
    assert_eq!(
        out["runs"][1]["settings"]["target_gross_budget_jpy"],
        1_000_000
    );
    // The small cash buys fewer or other lots: the runs part in some window.
    let compare = &out["compare"][0];
    assert_eq!(compare["a"]["initial_cash"], "1000000");
    assert_eq!(compare["b"]["initial_cash"], "30000");
    assert_eq!(compare["b"]["settings"]["minimum_purchasable_lots"], 1);
    assert!(compare["parted"].as_u64().unwrap() > 0, "{compare}");
    let first = compare["first"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| !f.is_null())
        .unwrap();
    assert!(["INSTRUMENTS", "QUANTITY"].contains(&first["kind"].as_str().unwrap()));
    assert!(!first["differences"].as_array().unwrap().is_empty());
    assert!(first["a"]["cash"].is_number() && first["b"]["cash"].is_number());
    // The scratch directory is emptied.
    assert!(!scratch.path().join("run").exists());
}

fn expected_return(view: &View, from: Date, to: Date, cash: &str, settings: Settings) -> f64 {
    expected_summary(view, from, to, cash, settings)
        .result
        .total_return
}

/// The summary of the Preview of `from..=to` alone.
fn expected_summary(
    view: &View,
    from: Date,
    to: Date,
    cash: &str,
    settings: Settings,
) -> qrp_strategy::Summary {
    summary_of(view, &definition(), from, to, cash, settings)
}

fn summary_of(
    view: &View,
    definition: &Definition,
    from: Date,
    to: Date,
    cash: &str,
    settings: Settings,
) -> qrp_strategy::Summary {
    summary_with(view, definition, 3, 3, from, to, cash, settings)
}

/// The definition as the Service has it: lowered from its script (a position-reading Exit is
/// the held-only column there).
fn lowered_of(d: &Definition) -> Definition {
    lower(&lift(d)).expect("a script that lowers").definition()
}

#[allow(clippy::too_many_arguments)]
fn summary_with(
    view: &View,
    definition: &Definition,
    w: i64,
    slots: u32,
    from: Date,
    to: Date,
    cash: &str,
    settings: Settings,
) -> qrp_strategy::Summary {
    let area = tempfile::tempdir().unwrap();
    preview(
        view,
        &lowered_of(definition),
        &[("w", qrp_dsl::ParamValue::Int(w))],
        &PreviewRequest {
            holding: qrp_strategy::Holding {
                max_positions: Some(slots),
                ..Default::default()
            },
            from,
            to,
            initial_cash: cash.parse::<Decimal>().unwrap(),
            costs: Costs {
                commission_rate: 0.0,
                slippage_bps: 0.0,
                withholding_tax: false,
            },
            settings,
            sizing: qrp_strategy::providers::TACHIBANA,
            provider: qrp_strategy::providers::Provider::Rate,
            record_volume: false,
        },
        area.path(),
        |_| std::ops::ControlFlow::Continue(()),
    )
    .unwrap()
}

#[test]
fn limits_on_the_positions_are_an_axis() {
    let (_root, mut view, _) = world();
    let portfolio = compile(
        &query(json!({
            "vary": [limits(&[1, 5]), cashes(&[1000000, 300000])],
            "compare": true,
        })),
        &resolve,
    )
    .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap();
    // Each limit with each cash, the limit outside.
    let runs = out["runs"].as_array().unwrap();
    let labels: Vec<(u64, &str)> = runs
        .iter()
        .map(|r| {
            (
                r["max_positions"].as_u64().unwrap(),
                r["initial_cash"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        labels,
        [(1, "1000000"), (1, "300000"), (5, "1000000"), (5, "300000")]
    );
    let mut differ = false;
    for row in out["rows"].as_array().unwrap() {
        let (from, to) = (
            day(row["from"].as_str().unwrap()),
            day(row["to"].as_str().unwrap()),
        );
        for (r, (limit, cash)) in [(1, "1000000"), (1, "300000"), (5, "1000000"), (5, "300000")]
            .into_iter()
            .enumerate()
        {
            let summary = summary_with(
                &view,
                &Definition {
                    exit_signal: None,
                    exit_threshold: None,
                    ..definition()
                },
                3,
                limit,
                from,
                to,
                cash,
                SETTINGS,
            );
            assert_eq!(
                row["runs"][r]["total_return"].as_f64().unwrap(),
                summary.result.total_return,
                "{from} {r}"
            );
            assert_eq!(row["runs"][r]["fills"], summary.counts.fills);
        }
        differ |= row["runs"][0]["total_return"] != row["runs"][2]["total_return"];
    }
    assert!(differ, "the limit changes some window");
    assert_eq!(out["compare"][2]["b"]["max_positions"], 5);
    // Without the axis the label names the definition's limit.
    let plain = compile(&query(json!({})), &resolve).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &plain,
        &scratch.path().join("run"),
    )
    .unwrap();
    assert_eq!(out["runs"][0]["max_positions"], 3);
}

/// A budget per instrument is an axis beside the limit (quantity-engine.md §4.8b): each run is the
/// Preview with that budget, the label names it, and a run without one keeps its label and id.
#[test]
fn a_budget_per_instrument_is_an_axis_and_each_run_is_the_preview_of_it() {
    let (_root, mut view, _) = world();
    let budgets = patches("budget", "position_budget", &[json!(60_000), json!(null)]);
    let query_json = query(json!({"vary": [limits(&[5]), budgets], "initial_cash": 1000000}));
    let portfolio = compile(&query_json, &resolve).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap();
    let runs = out["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0]["position_budget"], 60_000);
    assert!(runs[1].get("position_budget").is_none(), "{}", runs[1]);
    let mut differ = false;
    for row in out["rows"].as_array().unwrap() {
        let (from, to) = (
            day(row["from"].as_str().unwrap()),
            day(row["to"].as_str().unwrap()),
        );
        for (r, budget) in [Some(60_000u64), None].into_iter().enumerate() {
            let area = tempfile::tempdir().unwrap();
            let summary = preview(
                &view,
                &lowered_of(&Definition {
                    exit_signal: None,
                    exit_threshold: None,
                    ..definition()
                }),
                &[("w", qrp_dsl::ParamValue::Int(3))],
                &PreviewRequest {
                    holding: qrp_strategy::Holding {
                        max_positions: Some(5),
                        position_budget: budget,
                        ..Default::default()
                    },
                    from,
                    to,
                    initial_cash: "1000000".parse::<Decimal>().unwrap(),
                    costs: Costs {
                        commission_rate: 0.0,
                        slippage_bps: 0.0,
                        withholding_tax: false,
                    },
                    settings: SETTINGS,
                    sizing: qrp_strategy::providers::TACHIBANA,
                    provider: qrp_strategy::providers::Provider::Rate,
                    record_volume: false,
                },
                area.path(),
                |_| std::ops::ControlFlow::Continue(()),
            )
            .unwrap();
            assert_eq!(
                row["runs"][r]["total_return"].as_f64().unwrap(),
                summary.result.total_return,
                "{from} {r}"
            );
        }
        differ |= row["runs"][0]["total_return"] != row["runs"][1]["total_return"];
    }
    assert!(differ, "the budget changes some window");
    // A budget is a whole number of yen, and not given with a holding rule.
    for bad in [json!(0), json!(1.5), json!("1")] {
        let q = query(json!({"vary": [patches("budget", "position_budget", &[bad])]}));
        assert_eq!(
            compile(&q, &resolve).err().unwrap().code,
            "QQL_INVALID_QUERY"
        );
    }
    let both = query(
        json!({"vary": [patches("budget", "position_budget", &[json!(1000)]), patches("rule", "add_buy", &[json!("forbid")])]}),
    );
    assert_eq!(
        compile(&both, &resolve).err().unwrap().code,
        "RUN_POSITION_BUDGET_WITH_HOLDING_RULE"
    );
}

#[test]
fn the_selection_is_an_axis_and_each_run_is_the_preview_of_its_definition() {
    let (_root, mut view, _) = world();
    let portfolio = compile(
        &query(json!({
            "vary": [patches("selection", "select_add", &[json!(["s.close > 0"]), json!(["s.close < 0"])])],
        })),
        &resolve,
    )
    .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap();
    for row in out["rows"].as_array().unwrap() {
        let (from, to) = (
            day(row["from"].as_str().unwrap()),
            day(row["to"].as_str().unwrap()),
        );
        for (r, selection) in ["s.close > 0", "s.close < 0"].into_iter().enumerate() {
            let summary = summary_of(
                &view,
                &Definition {
                    exit_signal: None,
                    exit_threshold: None,
                    selection: Some(selection.to_owned()),
                    ..definition()
                },
                from,
                to,
                "1000000",
                SETTINGS,
            );
            assert_eq!(
                row["runs"][r]["total_return"].as_f64().unwrap(),
                summary.result.total_return,
                "{from} {selection}"
            );
            assert_eq!(row["runs"][r]["fills"], summary.counts.fills);
            // A Selection no instrument passes buys nothing.
            if r == 1 {
                assert_eq!(summary.counts.fills, 0);
            }
        }
    }
    // A Selection that always holds trades as the Strategy without one does.
    let plain = summary_of(
        &view,
        &definition(),
        day(out["rows"][0]["from"].as_str().unwrap()),
        day(out["rows"][0]["to"].as_str().unwrap()),
        "1000000",
        SETTINGS,
    );
    assert_eq!(out["rows"][0]["runs"][0]["fills"], plain.counts.fills);
    assert!(plain.counts.fills > 0);
}

#[test]
fn the_share_exit1_sells_is_an_axis_of_the_runs() {
    let (_root, mut view, _) = world();
    let ratios = [0.3, 0.5, 0.7];
    let portfolio = compile(
        &query(json!({
            "strategy": {"id": "first-stage", "version": 1},
            "vary": [patches("ratio", "exit1_ratio", &ratios.map(|r| json!(r)))],
        })),
        &resolve,
    )
    .unwrap();
    // The runs differ only in a run field: one evaluation for the three.
    assert_eq!(portfolio.sets.len(), 1);
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap();
    let mut differ = false;
    for row in out["rows"].as_array().unwrap() {
        let (from, to) = (
            day(row["from"].as_str().unwrap()),
            day(row["to"].as_str().unwrap()),
        );
        let alone = |ratio: Option<f64>| {
            summary_of(
                &view,
                &Definition {
                    exit1_ratio: ratio,
                    ..x()
                },
                from,
                to,
                "1000000",
                SETTINGS,
            )
        };
        for (r, ratio) in ratios.into_iter().enumerate() {
            assert_eq!(
                row["runs"][r]["total_return"].as_f64().unwrap(),
                alone(Some(ratio)).result.total_return,
                "{from} {ratio}"
            );
        }
        // A half given as 0.5 is the default half.
        assert_eq!(
            alone(Some(0.5)).result.total_return,
            alone(None).result.total_return
        );
        differ |= row["runs"][0]["total_return"] != row["runs"][2]["total_return"];
    }
    assert!(differ, "the share changes some window");
}

/// A run that drops the base's share (null: the default half) is not the base's run: the two
/// are different computations, not a duplicate; the same drop twice is.
#[test]
fn dropping_the_base_share_of_exit1_is_a_run_of_its_own() {
    let (_root, mut view, _) = world();
    let both = compile(
        &query(json!({
            "strategy": {"id": "first-stage-30", "version": 1},
            "vary": [patches("ratio", "exit1_ratio", &[json!(null), json!(0.3)])],
        })),
        &resolve,
    )
    .unwrap();
    assert_eq!(both.runs.len(), 2);
    assert_eq!(both.sets.len(), 1);
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &both,
        &scratch.path().join("run"),
    )
    .unwrap();
    // The run without a share is the half; the other is the base's 30%.
    for row in out["rows"].as_array().unwrap() {
        let (from, to) = (
            day(row["from"].as_str().unwrap()),
            day(row["to"].as_str().unwrap()),
        );
        for (r, ratio) in [(0, None), (1, Some(0.3))] {
            let alone = summary_of(
                &view,
                &Definition {
                    exit1_ratio: ratio,
                    ..x()
                },
                from,
                to,
                "1000000",
                SETTINGS,
            );
            assert_eq!(
                row["runs"][r]["total_return"].as_f64().unwrap(),
                alone.result.total_return,
                "{from} {ratio:?}"
            );
        }
    }
    // The same drop twice is one computation.
    let code = |extra: Value| compile(&query(extra), &resolve).unwrap_err().code;
    assert_eq!(
        code(json!({
            "strategy": {"id": "first-stage-30", "version": 1},
            "vary": [patches("ratio", "exit1_ratio", &[json!(null), json!(null)])],
        })),
        "QQL_DUPLICATE_RUN"
    );
}

#[test]
fn a_share_that_is_not_a_number_is_refused() {
    let (_root, _view, _) = world();
    for share in [json!("half"), json!([0.3]), json!(true)] {
        let refused = compile(
            &query(json!({
                "strategy": {"id": "first-stage", "version": 1},
                "vary": [patches("ratio", "exit1_ratio", &[share.clone(), json!(0.3)])],
            })),
            &resolve,
        )
        .unwrap_err();
        assert_eq!(refused.code, "QQL_INVALID_QUERY", "{share}: {refused:?}");
        assert!(refused.message.contains("exit1_ratio"), "{refused:?}");
    }
}

#[test]
fn a_grid_runs_each_parameter_set() {
    let (_root, mut view, _) = world();
    let portfolio = compile(
        &query(json!({
            "vary": [values("w", json!([2, 3, 5])), cashes(&[1000000, 300000])],
            "split": {"at": "2024-05-01"},
            "compare": true,
        })),
        &resolve,
    )
    .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap();
    // The parameter sets outside, each with each cash.
    let runs = out["runs"].as_array().unwrap();
    let labels: Vec<(i64, &str)> = runs
        .iter()
        .map(|r| {
            (
                r["labels"]["w"].as_i64().unwrap(),
                r["initial_cash"].as_str().unwrap(),
            )
        })
        .collect();
    let expected = [
        (2, "1000000"),
        (2, "300000"),
        (3, "1000000"),
        (3, "300000"),
        (5, "1000000"),
        (5, "300000"),
    ];
    assert_eq!(labels, expected);
    let mut differ = false;
    for row in out["rows"].as_array().unwrap() {
        let (from, to) = (
            day(row["from"].as_str().unwrap()),
            day(row["to"].as_str().unwrap()),
        );
        for (r, (w, cash)) in expected.into_iter().enumerate() {
            let summary = summary_with(&view, &definition(), w, 3, from, to, cash, SETTINGS);
            let run = &row["runs"][r];
            assert_eq!(
                run["total_return"].as_f64().unwrap(),
                summary.result.total_return,
                "{from} {r}"
            );
            assert_eq!(
                run["final_equity"].as_f64().unwrap(),
                summary.result.final_equity
            );
            assert_eq!(run["fills"], summary.counts.fills);
        }
        differ |= row["runs"][0]["total_return"] != row["runs"][4]["total_return"];
    }
    assert!(differ, "the parameter changes some window");
    // The split and the comparison name the sets.
    assert_eq!(out["split"]["runs"][4]["labels"]["w"], 5);
    let best = &out["split"]["best_in_learn"];
    let r = best["run"].as_u64().unwrap() as usize;
    assert_eq!(best["labels"], out["runs"][r]["labels"]);
    assert_eq!(best["initial_cash"], out["runs"][r]["initial_cash"]);
    assert_eq!(out["compare"][2]["b"]["labels"]["w"], 3);
    // The scratch directory is emptied.
    assert!(!scratch.path().join("run").exists());
}

#[test]
fn a_split_orders_the_runs_by_the_learning_part() {
    let (_root, mut view, _) = world();
    let portfolio = compile(
        &query(json!({
            "vary": [limits(&[1, 2, 5])],
            "split": {"at": "2024-05-01"},
        })),
        &resolve,
    )
    .unwrap();
    assert_eq!(portfolio.canonical["split"], json!({"at": "2024-05-01"}));
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap();
    let rows = out["rows"].as_array().unwrap();
    let split = &out["split"];
    // 40-session windows from 02-01 to 07-01: those ending before 05-01 learn, those
    // starting on or after it evaluate, the others are across.
    let part = |p: &str| -> Vec<&Value> { rows.iter().filter(|r| r["part"] == p).collect() };
    let (learn, test) = (part("learn"), part("test"));
    for r in &learn {
        assert!(r["to"].as_str().unwrap() < "2024-05-01");
    }
    for r in &test {
        assert!(r["from"].as_str().unwrap() >= "2024-05-01");
    }
    assert_eq!(split["learn_windows"], learn.len());
    assert_eq!(split["test_windows"], test.len());
    assert_eq!(split["across"], rows.len() - learn.len() - test.len());
    assert!(!learn.is_empty() && !test.is_empty());
    // Each run's parts are the distributions of its windows in them.
    let median = |rows: &[&Value], r: usize| {
        let mut v: Vec<f64> = rows
            .iter()
            .map(|row| row["runs"][r]["total_return"].as_f64().unwrap())
            .collect();
        v.sort_by(f64::total_cmp);
        let n = v.len();
        if n % 2 == 1 {
            v[n / 2]
        } else {
            (v[n / 2 - 1] + v[n / 2]) / 2.0
        }
    };
    for r in 0..3 {
        assert_eq!(split["runs"][r]["learn"]["count"], learn.len());
        assert_eq!(
            split["runs"][r]["learn"]["median"].as_f64().unwrap(),
            median(&learn, r)
        );
        assert_eq!(
            split["runs"][r]["test"]["median"].as_f64().unwrap(),
            median(&test, r)
        );
    }
    assert_eq!(split["runs"][1]["max_positions"], 2);
    // The best run of the learning part, and its place in the evaluation part.
    let learn_medians: Vec<f64> = (0..3).map(|r| median(&learn, r)).collect();
    let test_medians: Vec<f64> = (0..3).map(|r| median(&test, r)).collect();
    let best = (0..3).fold(0, |b, r| {
        if learn_medians[r] > learn_medians[b] {
            r
        } else {
            b
        }
    });
    let best_in_learn = &split["best_in_learn"];
    assert_eq!(best_in_learn["run"], best);
    assert_eq!(
        best_in_learn["test_place"],
        1 + test_medians
            .iter()
            .filter(|m| **m > test_medians[best])
            .count()
    );
    // The Spearman of the medians: the Pearson of their ranks (1-based, ties averaged).
    let ranks = |v: &[f64]| -> Vec<f64> {
        v.iter()
            .map(|x| {
                let below = v.iter().filter(|y| *y < x).count() as f64;
                let equal = v.iter().filter(|y| *y == x).count() as f64;
                below + (equal + 1.0) / 2.0
            })
            .collect()
    };
    let (rl, rt) = (ranks(&learn_medians), ranks(&test_medians));
    let mean = 2.0;
    let cov: f64 = rl
        .iter()
        .zip(&rt)
        .map(|(a, b)| (a - mean) * (b - mean))
        .sum();
    let var = |r: &[f64]| r.iter().map(|a| (a - mean) * (a - mean)).sum::<f64>();
    let expected = cov / (var(&rl) * var(&rt)).sqrt();
    if expected.is_finite() {
        let got = split["rank_corr_medians"].as_f64().unwrap();
        assert!((got - expected).abs() < 1e-12, "{got} {expected}");
    } else {
        assert!(split["rank_corr_medians"].is_null());
    }
    // Without a split the canonical form, and so the id, are the ones of before.
    let plain = compile(&query(json!({})), &resolve).unwrap();
    assert!(plain.canonical.get("split").is_none());
    assert!(plain.canonical.get("grid").is_none());
    assert_eq!(plain.id, MONTHLY_ID);
}

#[test]
fn settings_are_an_axis() {
    let (_root, mut view, _) = world();
    // A price cap of 500 yen (the dearer instruments out) and of 5,000 yen.
    let settings = [
        Settings {
            target_gross_budget_jpy: 100_000,
            minimum_purchasable_lots: 2,
        },
        Settings {
            target_gross_budget_jpy: 1_000_000,
            minimum_purchasable_lots: 2,
        },
    ];
    let portfolio = compile(
        &query(json!({
            "vary": [
                patches("settings", "settings", &[
                    json!({"target_gross_budget_jpy": 100000, "minimum_purchasable_lots": 2}),
                    json!({"target_gross_budget_jpy": 1000000, "minimum_purchasable_lots": 2}),
                ]),
                cashes(&[1000000, 300000]),
            ],
            "compare": true,
        })),
        &resolve,
    )
    .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    // The Service's Settings are not needed when the query names its own.
    let out = run(&mut view, None, &portfolio, &scratch.path().join("run")).unwrap();
    // Settings-major: each Settings with each cash.
    let runs = out["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 4);
    let labels: Vec<(u64, &str)> = runs
        .iter()
        .map(|r| {
            (
                r["settings"]["target_gross_budget_jpy"].as_u64().unwrap(),
                r["initial_cash"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        labels,
        [
            (100_000, "1000000"),
            (100_000, "300000"),
            (1_000_000, "1000000"),
            (1_000_000, "300000")
        ]
    );
    let rows = out["rows"].as_array().unwrap();
    let mut differ = false;
    for row in rows {
        let (from, to) = (
            day(row["from"].as_str().unwrap()),
            day(row["to"].as_str().unwrap()),
        );
        for (r, (s, cash)) in [
            (settings[0], "1000000"),
            (settings[0], "300000"),
            (settings[1], "1000000"),
            (settings[1], "300000"),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                row["runs"][r]["total_return"].as_f64().unwrap(),
                expected_return(&view, from, to, cash, s),
                "{from} {r}"
            );
        }
        differ |= row["runs"][0]["total_return"] != row["runs"][2]["total_return"];
    }
    assert!(differ, "the price cap changes some window");
    // The first run against each other.
    let compare = out["compare"].as_array().unwrap();
    assert_eq!(compare.len(), 3);
    assert_eq!(
        compare[2]["b"]["settings"]["target_gross_budget_jpy"],
        1_000_000
    );
    assert_eq!(compare[2]["b"]["initial_cash"], "300000");
}

#[test]
fn a_definitions_minimum_lots_replace_the_services_and_the_axis_replaces_both() {
    let (_root, mut view, _) = world();
    let of = |extra: Value| {
        let mut q = query(json!({"strategy": {"id": "l", "version": 1}, "initial_cash": 1000000}));
        for (k, v) in extra.as_object().unwrap() {
            q[k] = v.clone();
        }
        compile(&q, &resolve).unwrap()
    };
    let scratch = tempfile::tempdir().unwrap();
    let service = run(
        &mut view,
        Some(&SETTINGS),
        &of(json!({})),
        &scratch.path().join("service"),
    )
    .unwrap();
    assert_eq!(
        service["runs"][0]["settings"]["minimum_purchasable_lots"],
        3
    );
    // The same as naming the definition's lots on the axis.
    let three = run(
        &mut view,
        Some(&SETTINGS),
        &of(json!({"settings": {"target_gross_budget_jpy": 1000000, "minimum_purchasable_lots": 3}})),
        &scratch.path().join("three"),
    )
    .unwrap();
    assert_eq!(service["rows"], three["rows"]);
    // The axis wins over the definition.
    let one = run(
        &mut view,
        Some(&SETTINGS),
        &of(json!({"settings": {"target_gross_budget_jpy": 1000000, "minimum_purchasable_lots": 1}})),
        &scratch.path().join("one"),
    )
    .unwrap();
    assert_eq!(one["runs"][0]["settings"]["minimum_purchasable_lots"], 1);
}

#[test]
fn windows_every_step_sessions() {
    let (_root, mut view, sessions) = world();
    let portfolio = compile(
        &query(json!({
            "windows": {"sessions": 40, "step_sessions": 15},
            "vary": null,
        })),
        &resolve,
    )
    .unwrap();
    assert_eq!(
        portfolio.canonical["windows"],
        json!({"sessions": 40, "step_sessions": 15})
    );
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap();
    // From the period's first session, every 15 sessions, while 40 sessions fit.
    let first = sessions.partition_point(|d| *d < day("2024-01-08"));
    let expected: Vec<String> = (first..sessions.len())
        .step_by(15)
        .filter(|k| k + 40 <= sessions.len())
        .map(|k| sessions[k].to_string())
        .collect();
    let rows = out["rows"].as_array().unwrap();
    let starts: Vec<&str> = rows.iter().map(|r| r["from"].as_str().unwrap()).collect();
    assert_eq!(starts, expected);
    assert!(starts.len() > 6, "{starts:?}");
    for row in rows {
        let (from, to) = (
            day(row["from"].as_str().unwrap()),
            day(row["to"].as_str().unwrap()),
        );
        let summary = expected_summary(&view, from, to, "1000000", SETTINGS);
        let run = &row["runs"][0];
        assert_eq!(
            run["total_return"].as_f64().unwrap(),
            summary.result.total_return
        );
        assert_eq!(
            run["maximum_drawdown"].as_f64().unwrap(),
            summary.result.maximum_drawdown
        );
        assert_eq!(
            run["final_equity"].as_f64().unwrap(),
            summary.result.final_equity
        );
        assert_eq!(run["fills"], summary.counts.fills);
    }
    // Without a step the canonical form, and so the id, are the monthly ones of before.
    let monthly = compile(&query(json!({"windows": {"sessions": 40}})), &resolve).unwrap();
    assert_eq!(monthly.canonical["windows"], json!({"sessions": 40}));
    assert_eq!(
        monthly.id,
        compile(
            &query(json!({"windows": {"sessions": 40, "step_sessions": null}})),
            &resolve
        )
        .unwrap()
        .id
    );
    assert_eq!(monthly.id, MONTHLY_ID);
}

/// The id of `query` with 40-session monthly windows as the first `portfolio` (#77) gave
/// it.
const MONTHLY_ID: &str = "ceed0ee10634971d6eef91c632f1c9ee231e7c01ea0aec5c15ef1334c0d324e3";

#[test]
fn refusals() {
    let code = |extra: Value| compile(&query(extra), &resolve).unwrap_err().code;
    assert_eq!(code(json!({"bogus": 1})), "QQL_INVALID_QUERY");
    assert_eq!(
        code(json!({"initial_cash": null})),
        "PREVIEW_CONDITION_REQUIRED"
    );
    assert_eq!(
        code(json!({"commission_rate": null})),
        "PREVIEW_CONDITION_REQUIRED"
    );
    assert_eq!(
        compile(&raw_query(json!({"vary": null, "compare": true})), &resolve)
            .unwrap_err()
            .code,
        "QQL_INVALID_QUERY"
    );
    let one = json!({"target_gross_budget_jpy": 100000, "minimum_purchasable_lots": 1});
    // Two runs of one computation are one run under two names.
    assert_eq!(
        code(json!({"vary": [patches("settings", "settings", &[one.clone(), one.clone()])]})),
        "QQL_DUPLICATE_RUN"
    );
    assert_eq!(
        code(
            json!({"settings": {"target_gross_budget_jpy": 100000, "minimum_purchasable_lots": 0}})
        ),
        "QQL_INVALID_QUERY"
    );
    // The form before `vary` is refused.
    assert_eq!(
        code(json!({"settings": [one.clone()]})),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(
        code(json!({"initial_cash": [1000000]})),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(code(json!({"grid": {"w": [2, 3]}})), "QQL_INVALID_QUERY");
    assert_eq!(code(json!({"max_positions": [1]})), "QQL_INVALID_QUERY");
    assert_eq!(code(json!({"sell_reasons": true})), "QQL_INVALID_QUERY");
    assert_eq!(code(json!({"capital_use": true})), "QQL_INVALID_QUERY");
    assert_eq!(code(json!({"vary": [limits(&[0])]})), "QQL_INVALID_QUERY");
    assert_eq!(
        code(json!({"vary": [values("w", json!([2, 2]))]})),
        "QQL_INVALID_QUERY"
    );
    // 1 and 1.0 are one value.
    assert_eq!(
        code(json!({"vary": [values("w", json!([1, 1.0]))]})),
        "QQL_INVALID_QUERY"
    );
    // A name the definition does not declare and a value of another type are refused
    // when the query is compiled, before any set runs.
    assert_eq!(
        code(json!({"vary": [values("w", json!([2, 3])), values("x", json!([1]))]})),
        "DSL_UNDECLARED_PARAMETER"
    );
    assert_eq!(
        code(json!({"vary": [values("w", json!([2, true]))]})),
        "DSL_PARAMETER_TYPE"
    );
    // An integer is a Number's value (JSON writers drop the `.0`); a fraction is never an
    // Int's.
    let number = |extra: Value| {
        let mut q = query(extra);
        q["strategy"] = json!({"id": "f", "version": 1});
        compile(&q, &resolve).map(|_| ()).map_err(|e| e.code)
    };
    assert_eq!(
        number(json!({"parameters": {"w": 3, "stop": 1}, "vary": null})),
        Ok(())
    );
    assert_eq!(number(json!({"parameters": {"w": 3, "stop": 1}})), Ok(()));
    assert_eq!(
        number(json!({"parameters": {"w": 3, "stop": 1}, "vary": [values("w", json!([2.5]))]})),
        Err("DSL_PARAMETER_TYPE")
    );
    assert_eq!(
        number(
            json!({"parameters": {"w": 3, "stop": 1}, "vary": [values("stop", json!([1, 1.0]))]})
        ),
        Err("QQL_INVALID_QUERY")
    );
    assert_eq!(
        code(json!({"vary": [values("w", json!([]))]})),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(
        code(json!({"vary": [values("w", json!(["a"]))]})),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(
        compile(&raw_query(json!({"vary": []})), &resolve)
            .unwrap_err()
            .code,
        "QQL_INVALID_QUERY"
    );
    // Two axes changing one thing, the runs of a query beyond the limit, and more sets than
    // are evaluated together.
    assert_eq!(
        code(
            json!({"vary": [values("w", json!([2])), json!({"name": "other", "parameter": "w", "values": [3]})]})
        ),
        "QQL_INVALID_QUERY"
    );
    let many: Vec<i64> = (1..=65).collect();
    assert_eq!(
        code(json!({"vary": [values("w", json!(many))]})),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(code(json!({"select": ["nothing"]})), "QQL_INVALID_QUERY");
    assert_eq!(code(json!({"average": ["nothing"]})), "QQL_INVALID_QUERY");
    assert_eq!(
        code(json!({"baseline": {"cash": "nothing"}})),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(code(json!({"by": ["nothing"]})), "QQL_INVALID_QUERY");
    assert_eq!(code(json!({"by": ["part"]})), "QQL_INVALID_QUERY");
    assert_eq!(
        code(json!({"split": {"at": "2024-05-01"}, "windows": null})),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(
        code(json!({"split": {"at": "2025-01-01"}})),
        "INVALID_RANGE"
    );
    assert_eq!(code(json!({"split": "2024-05-01"})), "QQL_INVALID_QUERY");
    assert_eq!(
        code(json!({"windows": {"sessions": 40, "step_sessions": 0}})),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(
        code(json!({"strategy": {"id": "x", "version": 1}})),
        "STRATEGY_NOT_FOUND"
    );
    assert_eq!(
        code(json!({"windows": {"sessions": 0}})),
        "QQL_INVALID_QUERY"
    );
    // The canonical form writes the defaults.
    let p = compile(
        &query(json!({"windows": null, "initial_cash": 5000})),
        &resolve,
    )
    .unwrap();
    assert_eq!(p.canonical["initial_cash"], json!("5000"));
    assert_eq!(p.canonical["compare"], false);
    assert!(p.canonical.get("settings").is_none());
    let (_root, mut view, _) = world();
    let scratch = tempfile::tempdir().unwrap();
    assert_eq!(
        run(&mut view, None, &p, scratch.path()).unwrap_err().code,
        "SETTINGS_REQUIRED"
    );
    // A window longer than the period.
    let p = compile(&query(json!({"windows": {"sessions": 2000}})), &resolve).unwrap();
    let error = run(&mut view, Some(&SETTINGS), &p, scratch.path()).unwrap_err();
    assert_eq!(error.code, "INVALID_RANGE");
    // The refusal says what the period holds and what a window needs.
    assert!(
        error.message.contains("2000営業日ぶん") && error.message.contains("月の最初の営業日"),
        "{}",
        error.message
    );
}

#[test]
fn the_sells_by_why_they_sold() {
    let (_root, mut view, _sessions) = world();
    let portfolio = compile(&query(json!({})), &resolve).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap();
    let rows = out["rows"].as_array().unwrap();
    for (c, cash) in ["1000000", "30000"].iter().enumerate() {
        let reasons = out["runs"][c]["sell_reasons"].as_array().unwrap();
        // The Exit's two operands; the definition has no exit1.
        let names: Vec<&str> = reasons
            .iter()
            .map(|r| r["reason"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "s.close < position.entry_price * 0.97",
                "position.bars_held >= 6"
            ]
        );
        let mut totals = [(0u64, 0u64, 0u64, 0.0f64); 2];
        for row in rows {
            let from = day(row["from"].as_str().unwrap());
            let to = day(row["to"].as_str().unwrap());
            let summary = expected_summary(&view, from, to, cash, SETTINGS);
            let run = &row["runs"][c];
            // The delisting's entry is left out of a run no window sold for it.
            let trades: Vec<u64> = summary
                .sell_reasons
                .iter()
                .filter(|r| r.reason != "delisting")
                .map(|r| r.trades)
                .collect();
            assert_eq!(run["sell_reason_trades"], json!(trades));
            // Every SELL has its reason, and without splits a trade is the fills'.
            let sells: u64 = summary.sell_reasons.iter().map(|r| r.sells).sum();
            assert_eq!(run["sells"], sells);
            assert_eq!(run["trades"], trades.iter().sum::<u64>());
            for (t, r) in totals.iter_mut().zip(&summary.sell_reasons) {
                t.0 += r.sells;
                t.1 += r.trades;
                t.2 += r.wins;
                t.3 += r.trade_return_sum;
            }
        }
        for (reason, t) in reasons.iter().zip(totals) {
            assert_eq!(reason["sells"], t.0);
            assert_eq!(reason["trades"], t.1);
            assert_eq!(reason["trades_per_window"]["count"], rows.len());
            if t.1 > 0 {
                assert_eq!(reason["trade_win_rate"], t.2 as f64 / t.1 as f64);
                assert_eq!(reason["mean_trade_return"], t.3 / t.1 as f64);
            }
        }
        // Both reasons sell in this world.
        assert!(totals.iter().all(|t| t.0 > 0), "{totals:?}");
    }
}

/// The series of the result page: per run, the band over every window and each window's
/// curve, the equity at each session over the initial cash, ending at the window's final
/// equity; the result is the one `run` gives.
#[test]
fn the_series_are_each_windows_equity_over_its_cash() {
    let (_root, mut view, _sessions) = world();
    let portfolio = compile(&query(json!({})), &resolve).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let alone = run(
        &mut view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("a"),
    )
    .unwrap();
    let (out, series) = run_with_series(
        &mut view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("b"),
    )
    .unwrap();
    assert_eq!(out, alone);
    let equity = series["equity"].as_array().unwrap();
    assert_eq!(equity.len(), 2);
    let rows = out["rows"].as_array().unwrap();
    for (r, cash) in [1_000_000.0, 30_000.0].iter().enumerate() {
        let run = &equity[r];
        assert_eq!(run["sessions"], 40);
        assert_eq!(run["at"], json!((0..40).collect::<Vec<_>>()));
        let curves = run["curves"].as_array().unwrap();
        assert_eq!(curves.len(), 6);
        let lasts: Vec<f64> = curves
            .iter()
            .enumerate()
            .map(|(w, c)| {
                assert_eq!(c["window"], w);
                let values = c["values"].as_array().unwrap();
                assert_eq!(values.len(), 40);
                let last = values[39].as_f64().unwrap();
                let final_equity = rows[w]["runs"][r]["final_equity"].as_f64().unwrap();
                assert!(
                    (last - final_equity / cash).abs() <= 5e-6,
                    "{last} {final_equity}"
                );
                last
            })
            .collect();
        // The band's last session is over the windows' last values.
        let mut sorted = lasts.clone();
        sorted.sort_by(f64::total_cmp);
        let median = run["band"]["median"][39].as_f64().unwrap();
        assert!(
            (median - (sorted[2] + sorted[3]) / 2.0).abs() <= 1e-5,
            "{median} {sorted:?}"
        );
        assert!(run["band"]["p05"][39].as_f64().unwrap() <= median);
        assert!(run["band"]["p95"][39].as_f64().unwrap() >= median);
    }
    assert!(!scratch.path().join("b").exists());
}

/// Long windows and many of them: at most `SERIES_POINTS` sessions and `SERIES_CURVES`
/// curves, evenly spaced with both ends.
#[test]
fn the_series_are_capped() {
    let (_root, mut view, _sessions) = world();
    let portfolio = compile(
        &query(json!({"windows": {"sessions": 2, "step_sessions": 1}, "vary": null})),
        &resolve,
    )
    .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let (out, series) =
        run_with_series(&mut view, Some(&SETTINGS), &portfolio, scratch.path()).unwrap();
    let windows = out["windows"].as_u64().unwrap() as usize;
    assert!(windows > qrp_qql::portfolio::SERIES_CURVES, "{windows}");
    let curves = series["equity"][0]["curves"].as_array().unwrap();
    assert_eq!(curves.len(), qrp_qql::portfolio::SERIES_CURVES);
    assert_eq!(curves[0]["window"], 0);
    assert_eq!(curves[curves.len() - 1]["window"], windows - 1);
    let (_, long) = run_with_series(
        &mut view,
        Some(&SETTINGS),
        &compile(&query(json!({"windows": null, "vary": null})), &resolve).unwrap(),
        &scratch.path().join("long"),
    )
    .unwrap();
    let run = &long["equity"][0];
    let sessions = run["sessions"].as_u64().unwrap() as usize;
    if sessions > qrp_qql::portfolio::SERIES_POINTS {
        let at = run["at"].as_array().unwrap();
        assert_eq!(at.len(), qrp_qql::portfolio::SERIES_POINTS);
        assert_eq!(at[0], 0);
        assert_eq!(at[at.len() - 1], sessions - 1);
    } else {
        assert_eq!(run["at"].as_array().unwrap().len(), sessions);
    }
}

#[test]
fn withholding_tax_is_off_unless_the_query_says_so_and_keeps_the_id_of_a_query_without_it() {
    let plain = compile(&query(json!({})), &resolve).unwrap();
    assert_eq!(plain.id, MONTHLY_ID);
    assert!(!plain.costs.withholding_tax);
    let off = compile(&query(json!({"withholding_tax": false})), &resolve).unwrap();
    assert_eq!(off.id, plain.id);
    let on = compile(&query(json!({"withholding_tax": true})), &resolve).unwrap();
    assert!(on.costs.withholding_tax);
    assert_ne!(on.id, plain.id);
    assert_eq!(on.canonical["withholding_tax"], true);
    let bad = compile(&query(json!({"withholding_tax": "yes"})), &resolve).unwrap_err();
    assert_eq!(bad.code, "QQL_INVALID_QUERY");
}

#[test]
fn the_provider_is_rate_unless_the_query_says_so_and_keeps_the_id_of_a_query_without_it() {
    let plain = compile(&query(json!({})), &resolve).unwrap();
    assert_eq!(plain.provider, qrp_strategy::providers::Provider::Rate);
    let rate = compile(&query(json!({"provider": "RATE"})), &resolve).unwrap();
    assert_eq!(rate.id, plain.id);
    let tachibana = compile(&query(json!({"provider": "TACHIBANA"})), &resolve).unwrap();
    assert_eq!(tachibana.provider.id(), "TACHIBANA");
    assert_ne!(tachibana.id, plain.id);
    assert_eq!(tachibana.canonical["provider"], "TACHIBANA");
    for bad in [json!("SBI"), json!(1)] {
        let error = compile(&query(json!({"provider": bad})), &resolve).unwrap_err();
        assert_eq!(error.code, "QQL_INVALID_QUERY");
    }
}

#[test]
fn a_window_opens_as_the_preview_it_was_run_as() {
    let (_root, mut view, _) = world();
    let portfolio = compile(
        &query(json!({"vary": [limits(&[1, 5]), cashes(&[1000000, 300000])]})),
        &resolve,
    )
    .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap();
    let rows = out["rows"].as_array().unwrap();
    for run in 0..4 {
        for (w, row) in rows.iter().enumerate() {
            let window =
                qrp_qql::portfolio::window_preview(&view, Some(&SETTINGS), &portfolio, run, w)
                    .unwrap();
            let named: Vec<(&str, qrp_dsl::ParamValue)> = window
                .parameters
                .iter()
                .map(|(n, v)| (n.as_str(), *v))
                .collect();
            let area = tempfile::tempdir().unwrap();
            let summary = preview(
                &view,
                &window.definition,
                &named,
                &window.request,
                area.path(),
                |_| std::ops::ControlFlow::Continue(()),
            )
            .unwrap();
            let expected = &row["runs"][run];
            assert_eq!(
                json!(summary.result.total_return),
                expected["total_return"],
                "run {run} window {w}"
            );
            assert_eq!(
                json!(summary.result.final_equity),
                expected["final_equity"],
                "run {run} window {w}"
            );
            assert_eq!(json!(summary.counts.fills), expected["fills"]);
        }
    }
    assert!(qrp_qql::portfolio::window_preview(&view, Some(&SETTINGS), &portfolio, 4, 0).is_err());
    assert!(
        qrp_qql::portfolio::window_preview(&view, Some(&SETTINGS), &portfolio, 0, rows.len())
            .is_err()
    );
}

#[test]
fn capital_use_shows_cash_concentration_and_the_buy_signals_that_could_not_be_paid() {
    let (_root, mut view, _) = world();
    let asked = compile(&query(json!({})), &resolve).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &asked,
        &scratch.path().join("run"),
    )
    .unwrap();
    for (r, run) in out["runs"].as_array().unwrap().iter().enumerate() {
        assert!(
            run["capital_use"]["cash_ratio_mean"]["count"]
                .as_u64()
                .unwrap()
                > 0
        );
        for row in out["rows"].as_array().unwrap() {
            let c = &row["runs"][r]["capital_use"];
            let cash = c["cash_ratio_mean"].as_f64().unwrap();
            let top = c["top_weight_max"].as_f64().unwrap();
            assert!((0.0..=1.0 + 1e-9).contains(&cash), "{c}");
            assert!((0.0..=1.0 + 1e-9).contains(&top), "{c}");
            assert!(top >= c["top_weight_mean"].as_f64().unwrap() - 1e-12, "{c}");
            let b = &c["buy_signals"];
            let sum: u64 = [
                "filled",
                "insufficient_cash_at_open",
                "no_open_price",
                "limit_day_unfilled",
                "insufficient_volume",
                "cancelled",
                "pending",
            ]
            .iter()
            .map(|k| b[k].as_u64().unwrap())
            .sum();
            assert_eq!(sum, b["signals"].as_u64().unwrap(), "{c}");
        }
    }
}

/// The results of `query` over the world.
fn result_of(view: &mut View, query: &Value) -> Value {
    let portfolio = compile(query, &resolve).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    run(
        view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap()
}

fn one_run(extra: Value) -> Value {
    let mut q = query(json!({"vary": null}));
    for (k, v) in extra.as_object().unwrap() {
        q[k] = v.clone();
    }
    q
}

#[test]
fn every_run_of_vary_is_the_query_of_that_run_alone() {
    let (_root, mut view, _) = world();
    let old_stop = "s.close < position.entry_price * 0.97";
    let new_stop = "s.close < position.entry_price * 0.95";
    let band = "rank(s.close) >= 0.5";
    let base = definition_json();
    let out = result_of(
        &mut view,
        &query(json!({
            "strategy": {"definition": base},
            "vary": [
                {"name": "band", "patches": {"all": {}, "upper": {"entry_add": [band]}}},
                {"name": "stop", "patches": {"a": {}, "b": {"exit_held_drop": [old_stop], "exit_held_add": [new_stop]}}},
                values("w", json!([2, 5])),
                limits(&[2]),
                cashes(&[1000000, 300000]),
            ],
        })),
    );
    let runs = out["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 16);
    for (r, run) in runs.iter().enumerate() {
        let mut definition = definition_json();
        let mut script = definition["script"].as_str().unwrap().to_owned();
        if run["labels"]["band"] == "upper" {
            script = add_condition(&script, Call::Entry, band).unwrap();
        }
        if run["labels"]["stop"] == "b" {
            script = drop_condition(&script, Call::ExitHeld, old_stop).unwrap();
            script = add_condition(&script, Call::ExitHeld, new_stop).unwrap();
        }
        definition["script"] = json!(script);
        let alone = result_of(
            &mut view,
            &one_run(json!({
                "strategy": {"definition": definition},
                "vary": [limits(&[2])],
                "parameters": {"w": run["labels"]["w"]},
                "initial_cash": run["initial_cash"],
            })),
        );
        assert_eq!(run["total_return"], alone["runs"][0]["total_return"], "{r}");
        for (row, one) in out["rows"]
            .as_array()
            .unwrap()
            .iter()
            .zip(alone["rows"].as_array().unwrap())
        {
            assert_eq!(row["runs"][r], one["runs"][0], "{r}");
        }
    }
}

/// The definition of the world as a query writes it.
fn definition_json() -> Value {
    let d = definition();
    json!({
        "script": lift(&d),
    })
}

#[test]
fn the_exit_of_the_market_is_part_of_the_computation() {
    // The Exit a held instrument is sold by is the same here, but one of them stops a buy on
    // the days `s.close < 90` and the other does not: two computations, two ids.
    let id = |exits: &str| {
        let script = format!(
            "$w:3\nimport primary jquants.equity.daily as s\nentry(score = linear_score(rolling_mean(s.close, $w) - s.close, -4, 4), threshold = 0.6)\n{exits}\n"
        );
        compile(
            &one_run(json!({"strategy": {"definition": {"script": script}}})),
            &resolve,
        )
        .unwrap()
        .id
    };
    let split = id("exit(s.close < 90)\nexit_held(position.bars_held >= 5)");
    let together = id("exit_held(s.close < 90, position.bars_held >= 5)");
    assert_ne!(split, together);
    // The same split written again is the same computation.
    assert_eq!(
        split,
        id("exit_held(position.bars_held >= 5)\nexit(s.close < 90)")
    );
}

#[test]
fn one_computation_has_one_id() {
    let id = |q: Value| compile(&q, &resolve).unwrap().id;
    let saved = id(one_run(json!({})));
    // A saved version and its definition, and the expressions however they are spaced.
    assert_eq!(
        saved,
        id(one_run(
            json!({"strategy": {"definition": definition_json()}})
        ))
    );
    let mut spaced = definition_json();
    spaced["script"] = json!(spaced["script"].as_str().unwrap().replace(
        "s.close < position.entry_price * 0.97",
        "  s.close   <   position.entry_price*0.97 "
    ));
    assert_eq!(
        saved,
        id(one_run(json!({"strategy": {"definition": spaced}})))
    );
    // What is answered is no part of the computation.
    assert_eq!(
        saved,
        id(one_run(json!({"select": ["total_return.median"]})))
    );
    // The canonical form is the resolved definition, the version beside it, and runs again
    // to the same id.
    let canonical = compile(&one_run(json!({})), &resolve).unwrap().canonical;
    assert_eq!(canonical["source"], json!({"id": "s", "version": 1}));
    assert!(canonical["strategy"]["definition"]["script"].is_string());
    assert_eq!(saved, id(canonical));
    // An axis of one option is the run it names, under a label.
    assert_ne!(
        saved,
        id(one_run(json!({"vary": [values("w", json!([3]))]})))
    );
    assert_ne!(saved, id(one_run(json!({"parameters": {"w": 4}}))));
    // Two options that come to one computation are refused.
    let refused = compile(
        &one_run(json!({"vary": [{"name": "stop", "patches": {
            "a": {},
            "b": {"script": definition_json()["script"].as_str().unwrap().replace("s.close < position.entry_price * 0.97", "s.close<position.entry_price*0.97")},
        }}]})),
        &resolve,
    )
    .unwrap_err();
    assert_eq!(refused.code, "QQL_DUPLICATE_RUN");
    assert!(refused.message.contains("stop"), "{}", refused.message);
}

#[test]
fn a_run_the_data_refuses_has_a_reason_and_the_others_go_on() {
    let (_root, mut view, _) = world();
    let q = query(json!({
        "vary": [values("w", json!([3, 150])), json!({"name": "seed", "parameter": "stop", "values": [0.97, 0.95]})],
        "strategy": {"definition": {
            "script": "$w:3\n$stop:0.97\nimport primary jquants.equity.daily as s\nentry(score = linear_score(rolling_mean(s.close, $w) - s.close, -4, 4), threshold = 0.6)\nexit_held(s.close < position.entry_price * $stop, position.bars_held >= 6)",
            "max_positions": 3,
        }},
        "parameters": {"w": 3, "stop": 0.97},
        "average": ["seed"],
        "split": {"at": "2024-05-01"},
        "by": ["part"],
    }));
    let out = result_of(&mut view, &q);
    let runs = out["runs"].as_array().unwrap();
    assert_eq!(runs[0].get("refused"), None);
    assert_eq!(runs[2]["refused"]["code"], "DSL_INSUFFICIENT_HISTORY");
    assert_eq!(runs[2]["total_return"]["count"], 0);
    assert!(out["rows"][0]["runs"][2]["total_return"].is_null());
    let groups = out["groups"].as_array().unwrap();
    assert_eq!(groups[0]["refused"], json!([]));
    assert!(groups[0]["metrics"]["total_return"]["median"].is_number());
    // No mean of what is left.
    assert_eq!(groups[1]["refused"].as_array().unwrap().len(), 2);
    assert!(groups[1]["metrics"].is_null());
    assert!(groups[1]["by"].is_null());
    // The plan says so without evaluating.
    let portfolio = compile(&q, &resolve).unwrap();
    let plan = qrp_qql::portfolio::explain(&view, Some(&SETTINGS), &portfolio).unwrap();
    assert_eq!(plan["plan"]["runs"], 4);
    assert_eq!(plan["plan"]["sets"], 4);
    assert_eq!(plan["plan"]["windows"], out["windows"]);
    assert_eq!(plan["plan"]["refused"].as_array().unwrap().len(), 2);
    assert!(plan["plan"]["evaluated_nodes"].as_u64() < plan["plan"]["nodes"].as_u64());
    assert!(
        plan["text"]
            .as_str()
            .unwrap()
            .contains("拒否される流し方: 2本"),
        "{plan}"
    );
    // All of them refused, the query is.
    let all = compile(
        &query(json!({"vary": [values("w", json!([150, 160]))]})),
        &resolve,
    )
    .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let refused = run(
        &mut view,
        Some(&SETTINGS),
        &all,
        &scratch.path().join("run"),
    )
    .unwrap_err();
    assert_eq!(refused.code, "DSL_INSUFFICIENT_HISTORY");
    // The first day a period can start on is a field of the refusal, not only in its text.
    if let Some(day) = refused.earliest_from.as_ref().expect("the field is set") {
        assert!(refused.message.contains(day), "{}", refused.message);
    }
}

#[test]
fn groups_average_divide_and_compare() {
    let (_root, mut view, _) = world();
    let out = result_of(
        &mut view,
        &query(json!({
            "vary": [values("w", json!([2, 3])), cashes(&[1000000, 300000])],
            "average": ["cash"],
            "baseline": {"w": 2},
            "split": {"at": "2024-05-01"},
            "by": ["part", "start_year"],
        })),
    );
    let groups = out["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 2);
    let runs = out["runs"].as_array().unwrap();
    let rows = out["rows"].as_array().unwrap();
    let mean = |a: &Value, b: &Value| (a.as_f64().unwrap() + b.as_f64().unwrap()) / 2.0;
    for (g, group) in groups.iter().enumerate() {
        assert_eq!(group["labels"], json!({"w": g + 2, "slots": "slots"}));
        assert_eq!(group["runs"], json!([2 * g, 2 * g + 1]));
        let (a, b) = (&runs[2 * g], &runs[2 * g + 1]);
        let metrics = &group["metrics"];
        let median = metrics["total_return"]["median"].as_f64().unwrap();
        assert!(
            (median - mean(&a["total_return"]["median"], &b["total_return"]["median"])).abs()
                < 1e-12
        );
        let low = a["total_return"]["median"]
            .as_f64()
            .unwrap()
            .min(b["total_return"]["median"].as_f64().unwrap());
        assert_eq!(
            metrics["total_return"]["median_range"][0].as_f64(),
            Some(low)
        );
        assert!(metrics["beats"]["mkt_capw_return"].is_number());
        assert!(metrics["capital_use"]["cash_ratio_mean"]["median"].is_number());
        // Each part has the windows of the part, and the windows add up.
        let part = &group["by"]["part"];
        let of = |name: &str| part[name]["windows"].as_u64().unwrap();
        assert_eq!(of("learn"), out["split"]["learn_windows"].as_u64().unwrap());
        assert_eq!(of("test"), out["split"]["test_windows"].as_u64().unwrap());
        assert_eq!(of("learn") + of("test") + of("across"), rows.len() as u64);
        assert_eq!(group["by"]["start_year"]["2024"]["windows"], rows.len());
    }
    // Against the baseline: the mean of each window's two runs, window by window.
    assert_eq!(
        groups[0]["diff"]["median_of_differences"].as_f64(),
        Some(0.0)
    );
    let mut differences: Vec<f64> = rows
        .iter()
        .map(|row| {
            let r = &row["runs"];
            mean(&r[2]["total_return"], &r[3]["total_return"])
                - mean(&r[0]["total_return"], &r[1]["total_return"])
        })
        .collect();
    differences.sort_by(f64::total_cmp);
    let n = differences.len();
    let median = (differences[(n - 1) / 2] + differences[n / 2]) / 2.0;
    let got = groups[1]["diff"]["median_of_differences"].as_f64().unwrap();
    assert!((got - median).abs() < 1e-12, "{got} {median}");
    let share = differences.iter().filter(|d| **d > 0.0).count() as f64 / n as f64;
    assert_eq!(groups[1]["diff"]["beats_baseline"].as_f64(), Some(share));
}

#[test]
fn a_part_without_windows_has_no_values_and_refuses_nothing() {
    let (_root, mut view, _) = world();
    let out = result_of(
        &mut view,
        &one_run(json!({"split": {"at": "2024-01-09"}, "by": ["part"]})),
    );
    assert_eq!(out["split"]["learn_windows"].as_u64(), Some(0));
    assert_eq!(out["split"]["runs"][0]["learn"]["count"].as_u64(), Some(0));
    assert!(out["split"]["best_in_learn"].is_null());
    let learn = &out["groups"][0]["by"]["part"]["learn"];
    assert_eq!(learn["windows"].as_u64(), Some(0));
    assert_eq!(
        learn["metrics"]["total_return"]["count"].as_f64(),
        Some(0.0)
    );
}

#[test]
fn select_only_chooses_what_is_answered() {
    let (_root, mut view, _) = world();
    let q = query(json!({"average": ["cash"], "select": ["total_return.median", "rows"]}));
    let out = result_of(&mut view, &q);
    let select = |s: Value| qrp_qql::portfolio::selected(&out, &s);
    // Without it: the groups, the benchmarks and what is left out.
    let plain = select(Value::Null);
    assert!(plain.get("rows").is_none() && plain.get("runs").is_none());
    assert_eq!(plain["omitted"], json!(["rows", "runs"]));
    assert_eq!(plain["groups"], out["groups"]);
    assert_eq!(plain["benchmarks"], out["benchmarks"]);
    // A path and a section.
    let some = select(q["select"].clone());
    assert_eq!(some["rows"], out["rows"]);
    assert!(some.get("runs").is_none());
    let metrics = &some["groups"][0]["metrics"];
    assert_eq!(metrics.as_object().unwrap().len(), 1);
    assert_eq!(
        metrics["total_return"]["median"],
        out["groups"][0]["metrics"]["total_return"]["median"]
    );
    assert_eq!(
        metrics["total_return"]["median_range"],
        out["groups"][0]["metrics"]["total_return"]["median_range"]
    );
    assert!(metrics["total_return"].get("p05").is_none());
    // All of it.
    assert_eq!(select(json!(["*"])), out);
}

#[test]
fn the_form_before_vary_is_known_as_old() {
    use qrp_qql::portfolio::is_old_form;
    for old in [
        json!({"kind": "portfolio", "initial_cash": ["1000000"]}),
        json!({"kind": "portfolio", "initial_cash": "1000000", "grid": {"w": [1]}}),
        json!({"kind": "portfolio", "initial_cash": "1000000", "sell_reasons": true}),
    ] {
        assert!(is_old_form(&old), "{old}");
    }
    assert!(!is_old_form(
        &compile(&query(json!({})), &resolve).unwrap().canonical
    ));
    assert!(!is_old_form(&json!({"kind": "search", "initial_cash": []})));
}

#[test]
fn integers_beyond_a_double_stay_apart() {
    let definition = json!({
        "script": "$n:1\nimport primary jquants.equity.daily as s\nentry($n == 9007199254740992 & s.close > 0, score = linear_score(s.close, 0, 1), threshold = 0.6)\nexit_held(position.bars_held >= 6)",
    });
    let q = |n: i64, m: i64| {
        json!({
            "kind": "portfolio",
            "strategy": {"definition": definition},
            "parameters": {"n": 1},
            "period": {"from": "2024-01-08", "to": "2024-08-30"},
            "windows": {"sessions": 40},
            "initial_cash": 1000000,
            "commission_rate": 0.0,
            "slippage_bps": 0.0,
            "vary": [{"name": "n", "patches": {
                "a": {"parameters": {"n": n}, "initial_cash": 1000000},
                "b": {"parameters": {"n": m}, "initial_cash": 2000000},
            }}],
        })
    };
    let portfolio = compile(&q(9007199254740992, 9007199254740993), &resolve).unwrap();
    assert_eq!(portfolio.sets.len(), 2);
}

#[test]
fn select_refuses_a_path_that_is_not_there_and_compare_is_named() {
    let (_root, mut view, _) = world();
    let code = |path: &str| {
        compile(&query(json!({"select": [path]})), &resolve)
            .map(|_| "ok")
            .unwrap_or_else(|e| e.code)
    };
    for good in [
        "total_return",
        "total_return.median",
        "total_return.median_range",
        "beats.mkt_capw_return",
        "capital_use.cash_ratio_mean.median",
    ] {
        assert_eq!(code(good), "ok", "{good}");
    }
    for bad in [
        "total_return.not_a_metric",
        "beats.median",
        "capital_use.nothing",
        "capital_use.cash_ratio_mean.nothing",
        "sells.median.more",
    ] {
        assert_eq!(code(bad), "QQL_INVALID_QUERY", "{bad}");
    }
    let out = result_of(&mut view, &query(json!({"compare": true})));
    let select = |s: Value| qrp_qql::portfolio::selected(&out, &s);
    assert!(select(Value::Null).get("compare").is_some());
    let without = select(json!(["rows"]));
    assert!(without.get("compare").is_none());
    assert!(
        without["omitted"]
            .as_array()
            .unwrap()
            .contains(&json!("compare"))
    );
    assert_eq!(select(json!(["compare"]))["compare"], out["compare"]);
}

#[test]
fn a_mean_has_the_same_form_in_any_order_of_the_runs() {
    let (_root, mut view, _) = world();
    // One run buys nothing: its distributions of the trades are empty.
    let nothing = "s.close < 0";
    let mut out = |labels: [&str; 2]| {
        let mut patches = serde_json::Map::new();
        patches.insert(labels[0].into(), json!({"entry_add": [nothing]}));
        patches.insert(labels[1].into(), json!({}));
        let q = query(json!({
            "strategy": {"definition": definition_json()},
            "vary": [{"name": "v", "patches": patches}],
            "average": ["v"],
        }));
        result_of(&mut view, &q)["groups"][0]["metrics"]["trade_win_rate"].clone()
    };
    let (first, second) = (out(["a", "b"]), out(["b", "a"]));
    assert_eq!(first, second);
    assert!(first["median"].is_null(), "{first}");
}

#[test]
fn deflate_tells_how_much_the_best_run_owes_to_the_choice() {
    let (_root, mut view, _) = world();
    let scratch = tempfile::tempdir().unwrap();
    let go = |view: &mut View, extra: Value| {
        let portfolio = compile(&query(extra), &resolve).unwrap();
        let id = portfolio.id.clone();
        let out = run(
            view,
            Some(&SETTINGS),
            &portfolio,
            &scratch.path().join("run"),
        )
        .unwrap();
        (id, out)
    };
    let vary = json!({"vary": [limits(&[1, 3, 5])]});
    let (plain_id, plain) = go(&mut view, vary.clone());
    // Without `deflate` the query's id and result are what they were.
    assert!(plain.get("deflated").is_none());
    let (id, out) = go(&mut view, json!({"vary": vary["vary"], "deflate": true}));
    assert_ne!(id, plain_id);
    for key in ["runs", "rows", "groups", "benchmarks"] {
        assert_eq!(out[key], plain[key], "{key}");
    }
    let d = &out["deflated"];
    // Windows of 40 sessions starting each month overlap; only the ones that do not are used.
    let windows = out["windows"].as_u64().unwrap();
    let used = d["windows_used"].as_u64().unwrap();
    assert!(used >= 1 && used < windows, "{used} of {windows}");
    assert_eq!(
        d["windows_used"].as_u64().unwrap() + d["windows_skipped"].as_u64().unwrap(),
        windows
    );
    assert_eq!(
        d["trials"],
        json!({"this_query": 3, "prior": 0, "total": 3})
    );
    assert_eq!(d["runs"].as_array().unwrap().len(), 3);
    assert_eq!(d["sr_variance_source"], "runs");
    assert!(d["days"].as_u64().unwrap() > 40);
    // The best run is the one with the largest daily Sharpe ratio, and the bar chance sets
    // is above zero with three trials.
    let sharpes: Vec<f64> = d["runs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["sharpe_daily"].as_f64())
        .collect();
    let best = &d["best"];
    {
        let best_sharpe = best["sharpe_daily"].as_f64().unwrap();
        let largest = sharpes.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert_eq!(best_sharpe, largest);
        assert!(best["sr0_daily"].as_f64().unwrap() > 0.0);
        let dsr = best["dsr"].as_f64().unwrap();
        assert!((0.0..=1.0).contains(&dsr));
        assert!(dsr <= best["psr"].as_f64().unwrap());
    }
    // `select` names the section to read it; without it the answer leaves it out.
    let answer = qrp_qql::portfolio::selected(&out, &json!(["deflated"]));
    assert!(answer.get("deflated").is_some());
    let silent = qrp_qql::portfolio::selected(&out, &Value::Null);
    assert!(silent.get("deflated").is_none());
    assert!(
        silent["omitted"]
            .as_array()
            .unwrap()
            .contains(&json!("deflated"))
    );
    // A single run is one trial: no deflation, the chance bar is not given.
    let (_, one) = go(&mut view, json!({"vary": null, "deflate": true}));
    assert_eq!(one["deflated"]["trials"]["total"], 1);
    assert_eq!(one["deflated"]["sr_variance_source"], "unavailable");
    assert!(one["deflated"]["best"]["dsr"].is_null());
    // `deflate` is a boolean.
    let bad = compile(&query(json!({"deflate": "yes"})), &resolve).unwrap_err();
    assert_eq!(bad.code, "QQL_INVALID_QUERY");
}

/// A patch edits the script by name: a variable's expression, the arguments of a call.
#[test]
fn a_patch_edits_a_variable_or_the_arguments_of_a_call() {
    let script = "$w:3\nimport primary jquants.equity.daily as s\n\
        active = s.volume > 0\n\
        calm = s.close < 1000000\n\
        entry(active, calm, score = linear_score(rolling_mean(s.close, $w) - s.close, -4, 4), threshold = 0.6)\n\
        exit_held(s.close < position.entry_price * 0.97, position.bars_held >= 6)\n";
    let with = |patches: Value| {
        compile(
            &query(json!({
                "strategy": {"definition": {"script": script}},
                "vary": [{"name": "edit", "patches": patches}],
            })),
            &resolve,
        )
    };
    // A variable set, an argument dropped by its name, a condition added, a whole script.
    let portfolio = with(json!({
        "base": {},
        "set": {"set": {"calm": "s.close < 100"}},
        "drop": {"entry_drop": ["calm"]},
        "add": {"exit_add": ["s.close < 1"]},
        "script": {"script": script.replace("0.97", "0.9")},
    }))
    .unwrap();
    assert_eq!(portfolio.sets.len(), 5);
    let entries: Vec<String> = portfolio
        .sets
        .iter()
        .map(|set| set.definition.filter.clone().unwrap_or_default())
        .collect();
    assert!(entries.contains(&"s.volume > 0".to_owned()), "{entries:?}");
    assert!(
        entries.contains(&"s.volume > 0 & s.close < 100".to_owned()),
        "{entries:?}"
    );
    // What cannot be edited is refused with the reason.
    for (patch, code) in [
        (json!({"set": {"nothing": "1"}}), "STRATEGY_SCRIPT_VARIABLE"),
        (
            json!({"entry_drop": ["missing"]}),
            "STRATEGY_SCRIPT_ARGUMENT",
        ),
        (json!({"set": "calm"}), "QQL_INVALID_QUERY"),
        (json!({"entry_add": "s.close > 1"}), "QQL_INVALID_QUERY"),
    ] {
        assert_eq!(
            with(json!({"a": {}, "b": patch.clone()})).unwrap_err().code,
            code,
            "{patch}"
        );
    }
    // Two axes may not both replace the script, or one replace it while the other edits it.
    let clash = compile(
        &query(json!({
            "strategy": {"definition": {"script": script}},
            "vary": [
                {"name": "whole", "patches": {"a": {"script": script}, "b": {}}},
                {"name": "part", "patches": {"a": {"set": {"calm": "s.close < 100"}}, "b": {}}},
            ],
        })),
        &resolve,
    )
    .unwrap_err();
    assert_eq!(clash.code, "QQL_INVALID_QUERY");
    // A query recorded with a definition in the form before scripts cannot run again.
    assert!(qrp_qql::portfolio::is_old_form(&json!({
        "kind": "portfolio",
        "strategy": {"definition": {"declarations": "import primary jquants.equity.daily as s", "entry": "1", "exit": "0"}},
    })));
}

/// The summary of the Preview of `from..=to` under a run's own holding rule.
fn summary_held(
    view: &View,
    from: Date,
    to: Date,
    cash: &str,
    holding: qrp_strategy::Holding,
) -> qrp_strategy::Summary {
    let area = tempfile::tempdir().unwrap();
    preview(
        view,
        &lowered_of(&definition()),
        &[("w", qrp_dsl::ParamValue::Int(3))],
        &PreviewRequest {
            holding,
            from,
            to,
            initial_cash: cash.parse::<Decimal>().unwrap(),
            costs: Costs {
                commission_rate: 0.0,
                slippage_bps: 0.0,
                withholding_tax: false,
            },
            settings: SETTINGS,
            sizing: qrp_strategy::providers::TACHIBANA,
            provider: qrp_strategy::providers::Provider::Rate,
            record_volume: false,
        },
        area.path(),
        |_| std::ops::ControlFlow::Continue(()),
    )
    .unwrap()
}

#[test]
fn the_holding_rule_is_an_axis_and_drops_the_limit() {
    let (_root, mut view, _) = world();
    let portfolio = compile(
        &query(json!({
            "vary": [
                patches(
                    "buy",
                    "add_buy",
                    &[json!("forbid"), json!("merge"), json!("lots")],
                ),
                patches("res", "reserve_ratio", &[json!(0.0), json!(0.3)]),
            ],
        })),
        &resolve,
    )
    .unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap();
    let rules = [
        (AddBuy::Forbid, 0.0),
        (AddBuy::Forbid, 0.3),
        (AddBuy::Merge, 0.0),
        (AddBuy::Merge, 0.3),
        (AddBuy::Lots, 0.0),
        (AddBuy::Lots, 0.3),
    ];
    let mut differ = false;
    for run in out["runs"].as_array().unwrap() {
        // The definition's limit of 3 is not used.
        assert!(run["max_positions"].is_null(), "{run}");
    }
    for row in out["rows"].as_array().unwrap() {
        let (from, to) = (
            day(row["from"].as_str().unwrap()),
            day(row["to"].as_str().unwrap()),
        );
        for (r, (add_buy, reserve)) in rules.into_iter().enumerate() {
            let summary = summary_held(
                &view,
                from,
                to,
                "1000000",
                qrp_strategy::Holding {
                    position_budget: None,
                    max_positions: None,
                    add_buy: Some(add_buy),
                    reserve_ratio: Some(reserve),
                    account: Default::default(),
                },
            );
            assert_eq!(
                row["runs"][r]["total_return"].as_f64().unwrap(),
                summary.result.total_return,
                "{from} {r}"
            );
            assert_eq!(row["runs"][r]["fills"], summary.counts.fills, "{from} {r}");
        }
        differ |= row["runs"][0]["total_return"] != row["runs"][1]["total_return"]
            || row["runs"][0]["total_return"] != row["runs"][2]["total_return"];
    }
    assert!(differ, "the rule changes some window");
}

#[test]
fn a_holding_rule_that_is_not_one_is_refused() {
    let code = |extra: Value| compile(&query(extra), &resolve).err().map(|e| e.code);
    for (field, bad) in [
        ("add_buy", json!("average")),
        ("add_buy", json!(1)),
        ("reserve_ratio", json!(1.0)),
        ("reserve_ratio", json!(-0.1)),
        ("reserve_ratio", json!("0.3")),
    ] {
        assert_eq!(
            code(json!({"vary": [patches("x", field, std::slice::from_ref(&bad))]})),
            Some("QQL_INVALID_QUERY"),
            "{field} {bad}"
        );
    }
}

/// One operation of an `account` query: the fixture's Strategy over the whole period from
/// `cash`, holding up to 3.
fn operation(name: &str, priority: u32, cash: i64) -> Value {
    json!({
        "name": name,
        "priority": priority,
        "portfolio": {
            "kind": "portfolio",
            "strategy": {"id": "s", "version": 1},
            "parameters": {"w": 3},
            "period": {"from": "2024-01-08", "to": "2024-08-30"},
            "initial_cash": cash,
            "vary": [{"name": "slots", "patches": {"slots": {"max_positions": 3}}}],
            "commission_rate": 0.0,
            "slippage_bps": 0.0,
        },
    })
}

fn account_result(view: &mut View, query: &Value) -> Value {
    let account = qrp_qql::account::compile(query, &resolve).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    qrp_qql::account::run(view, Some(&SETTINGS), &account, scratch.path()).unwrap()
}

/// Operations whose allotments the account's cash covers are left alone: each is its own
/// Preview and the account is their sum. Where the allotments overlap, the one that comes
/// first by `priority` is still its Preview and the other is left out of what the cash
/// does not cover.
#[test]
fn an_account_replays_its_operations_on_one_cash_in_the_order_of_priority() {
    let (_data, mut view, _) = world();
    let alone = expected_summary(
        &view,
        day("2024-01-08"),
        day("2024-08-30"),
        "1000000",
        SETTINGS,
    );
    let own = alone.result.final_equity;
    assert!(alone.counts.fills > 4, "the fixture trades");
    for share in ["fixed", "pool"] {
        let covered = account_result(
            &mut view,
            &json!({
                "kind": "account", "cash": 2000000, "share": share,
                "operations": [operation("a", 1, 1000000), operation("b", 2, 1000000)],
            }),
        );
        assert_eq!(covered["left_out"]["count"], 0, "{covered}");
        assert_eq!(covered["account"]["short_mornings"], 0);
        for o in covered["operations"].as_array().unwrap() {
            assert_eq!(o["alone"]["final_equity"], json!(own), "{o}");
            assert_eq!(o["in_account"]["final_equity"], json!(own));
            assert_eq!(o["left_out"]["count"], 0);
        }
        let total = covered["account"]["final_equity"].as_f64().unwrap();
        assert!((total - 2.0 * own).abs() < 1e-6, "{total}");
        // Both hold the same instruments on the same days.
        assert_eq!(
            covered["account"]["buys_shared"],
            covered["account"]["buys_sent"]
        );
        assert!(covered["account"]["days_sharing_an_instrument"].as_u64() > Some(0));
    }
    // Each sized as if the whole million were its own.
    let mut pooled = |first: &str| {
        let priority = |name: &str| if name == first { 1 } else { 2 };
        account_result(
            &mut view,
            &json!({
                "kind": "account", "cash": 1000000, "share": "pool",
                "operations": [
                    operation("a", priority("a"), 1000000),
                    operation("b", priority("b"), 1000000),
                ],
            }),
        )
    };
    let a_first = pooled("a");
    let of = |result: &Value, name: &str| {
        result["operations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["name"] == name)
            .unwrap()
            .clone()
    };
    // The first morning the cash is short, the one that comes later is left out. Cash an
    // operation took on an earlier day is not given back for a later BUY of the other, so
    // the first is not simply its own Preview either: the order is of the morning.
    assert_eq!(a_first["left_out"]["listed"][0]["operation"], "b");
    assert_eq!(
        a_first["left_out"]["listed"][0]["note"],
        "ACCOUNT_POWER_SHORT"
    );
    assert!(a_first["account"]["short_mornings"].as_u64() > Some(0));
    for name in ["a", "b"] {
        let left = of(&a_first, name)["left_out"].clone();
        assert_eq!(
            left["by_note"]["ACCOUNT_POWER_SHORT"]["count"]
                .as_u64()
                .unwrap_or(0),
            left["count"].as_u64().unwrap(),
            "{left}"
        );
        assert_eq!(of(&a_first, name)["alone"]["final_equity"], json!(own));
    }
    let count = |name: &str| of(&a_first, name)["left_out"]["count"].as_u64().unwrap();
    assert_eq!(
        count("a") + count("b"),
        a_first["left_out"]["count"].as_u64().unwrap()
    );
    assert!(count("b") > 0);
    // The account is what its operations made of the one million.
    let made = |name: &str| {
        of(&a_first, name)["in_account"]["final_equity"]
            .as_f64()
            .unwrap()
            - 1_000_000.0
    };
    let total = a_first["account"]["final_equity"].as_f64().unwrap();
    assert!((total - 1_000_000.0 - made("a") - made("b")).abs() < 1e-6);
    // The other way round, the other is left out the same.
    let b_first = pooled("b");
    assert_eq!(
        of(&b_first, "b")["in_account"],
        of(&a_first, "a")["in_account"]
    );
    assert_eq!(of(&b_first, "a")["left_out"], of(&a_first, "b")["left_out"]);
    assert_eq!(
        b_first["account"]["final_equity"],
        a_first["account"]["final_equity"]
    );

    // The same query has the same id however it is written; what it refuses.
    let q = json!({
        "kind": "account", "cash": "1000000", "share": "pool",
        "operations": [operation("a", 1, 1000000)],
    });
    let compiled = qrp_qql::account::compile(&q, &resolve).unwrap();
    let again = qrp_qql::account::compile(&compiled.canonical, &resolve).unwrap();
    assert_eq!(again.id, compiled.id);
    let refused = |change: &dyn Fn(&mut Value)| {
        let mut q = q.clone();
        change(&mut q);
        qrp_qql::account::compile(&q, &resolve)
            .expect_err("refused")
            .message
    };
    assert!(refused(&|q| q["share"] = json!("half")).contains("share"));
    assert!(refused(&|q| q["cash"] = json!(0)).contains("cash"));
    assert!(refused(&|q| q["operations"] = json!([])).contains("operations"));
    assert!(refused(&|q| q["operations"][0]["priority"] = Value::Null).contains("priority"));
    assert!(
        refused(&|q| q["operations"][0]["portfolio"]["windows"] = json!({"sessions": 40}))
            .contains("windows")
    );
    assert!(
        refused(&|q| q["operations"][0]["portfolio"]["vary"] = json!([cashes(&[1000000, 30000])]))
            .contains("1本")
    );
    assert!(
        refused(&|q| {
            let mut other = operation("a", 2, 1000000);
            q["operations"].as_array_mut().unwrap().push(other.take());
        })
        .contains("重なって")
    );
    assert!(
        refused(&|q| {
            let mut other = operation("b", 2, 1000000);
            other["portfolio"]["period"]["from"] = json!("2024-02-01");
            q["operations"].as_array_mut().unwrap().push(other);
        })
        .contains("period")
    );
}

/// What a window of `portfolio` is against the Preview of its days, for the Strategies a
/// generator makes (a Filter of the market, an Exit and an exit1 that read the position): the
/// roles are evaluated once over the period and the windows cut from it, and each window's
/// return and fills are those of the Preview that starts on its first day. The query varies
/// the parameter `w` and the cash together (four runs), and each run of each window is the
/// Preview of those days with that `w` and that cash. A Preview the data refuses is left
/// (counted); a panic of either is a failure.
///
/// `PORT_SEED` (default 1) and `PORT_N` (default 12) set what is made.
#[test]
fn generated_strategies_run_every_window_as_the_preview_of_its_days() {
    use exprgen::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let env = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (seed, count) = (env("PORT_SEED", 1), env("PORT_N", 12) as usize);
    set_price_scale(35.0);
    std::panic::set_hook(Box::new(|_| {}));
    let (_root, view, _sessions) = world();
    let mut r = Rng::new(seed);
    let (mut compared, mut windows_compared, mut skipped) = (0, 0, 0);
    let mut failures = Vec::new();
    for n in 0..count {
        let market = Reads {
            position: false,
            snapshot: false,
            track: false,
        };
        let held = Reads {
            position: true,
            snapshot: false,
            track: false,
        };
        let mut d = definition();
        if r.chance(2) {
            d.filter = Some(cond(&mut r, 2, market).render());
        }
        d.exit = cond(&mut r, 3, held).render();
        if r.chance(3) {
            d.exit1 = Some(cond(&mut r, 3, held).render());
        }
        let label = format!(
            "#{n}: filter {:?} exit {} exit1 {:?}",
            d.filter, d.exit, d.exit1
        );
        let script = lift(&d);
        let Ok(lowered) = lower(&script) else {
            skipped += 1;
            continue;
        };
        let resolver = |_: &Value| -> Result<Resolved, QqlError> {
            Ok(Resolved {
                source: json!({"script": script.clone()}),
                definition: lowered.definition(),
            })
        };
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let portfolio = compile(
                &query(json!({"vary": [values("w", json!([2, 5])), cashes(&[1000000, 300000])]})),
                &resolver,
            )?;
            let scratch = tempfile::tempdir().unwrap();
            run(
                &mut DataPlane::new(_root.path()).open_view().unwrap(),
                Some(&SETTINGS),
                &portfolio,
                &scratch.path().join("run"),
            )
        }));
        let out = match outcome {
            Ok(Ok(out)) => out,
            Ok(Err(_)) => {
                skipped += 1;
                continue;
            }
            Err(_) => {
                failures.push(format!("portfolio panics\n  {label}"));
                continue;
            }
        };
        compared += 1;
        for row in out["rows"].as_array().unwrap() {
            let from = day(row["from"].as_str().unwrap());
            let to = day(row["to"].as_str().unwrap());
            for (r, run) in out["runs"].as_array().unwrap().iter().enumerate() {
                let w = run["labels"]["w"].as_i64().unwrap();
                let cash = run["initial_cash"].as_str().unwrap().to_owned();
                let preview = catch_unwind(AssertUnwindSafe(|| {
                    summary_with(&view, &d, w, 3, from, to, &cash, SETTINGS)
                }));
                let Ok(expected) = preview else {
                    skipped += 1;
                    continue;
                };
                let got = &row["runs"][r];
                windows_compared += 1;
                let (total, fills) = (got["total_return"].as_f64(), &got["fills"]);
                if total != Some(expected.result.total_return)
                    || *fills != json!(expected.counts.fills)
                {
                    failures.push(format!(
                        "window {from}..{to} w={w} cash={cash}: portfolio {total:?} fills {fills} / Preview {} fills {}\n  {label}",
                        expected.result.total_return, expected.counts.fills
                    ));
                }
            }
        }
    }
    let _ = std::panic::take_hook();
    println!(
        "PORT|seed={seed} n={count} strategies={compared} windows={windows_compared} skipped={skipped} failures={}",
        failures.len()
    );
    for f in failures.iter().take(8) {
        println!("{f}");
    }
    assert!(failures.is_empty(), "{} differ", failures.len());
}

/// `world_ended`'s view with the JPX list saying `code` (four digits) is delisted on `on`.
fn delisted(root: &TempDir, sessions: &[Date], code: &str, on: Date) -> View {
    use qrp_data::Delisted;
    let all = sessions.to_vec();
    let fetched = *all.last().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let next = move |d: Date| *all.iter().find(|s| **s > d).unwrap_or(&Date(d.0 + 1));
    ingest
        .add_delisting(
            fetched,
            Some(&[Delisted {
                date: on,
                name: "x".into(),
                code: code.into(),
                market: "プライム".into(),
                reason: "他社による買収".into(),
            }]),
            Some(&[]),
            &next,
        )
        .unwrap();
    ingest.publish().unwrap();
    plane.open_view().unwrap()
}

/// A holding settled at its delisting (quantity-engine.md §4.6a) gives the operation the cash
/// it was settled for, and an account whose cash covers the operation's allotment replays the
/// operation as its own Preview, the later BUYs included (旧Issue 1739: the replay valued the
/// shares at the last close for good and never paid the cash, so BUYs after it were left out
/// of the "cash short").
#[test]
fn an_account_gets_the_cash_of_a_settled_delisted_holding() {
    let mut settled = 0;
    let mut parted = Vec::new();
    for (k, code) in CODES.iter().enumerate() {
        for last in (60..150).step_by(7) {
            let (root, _, sessions) = world_ended(Some((k, last)));
            let mut view = delisted(&root, &sessions, &code[..4], sessions[last + 1]);
            let alone = expected_summary(
                &view,
                day("2024-01-08"),
                day("2024-08-30"),
                "1000000",
                SETTINGS,
            );
            if alone.settlements.is_empty() {
                continue;
            }
            settled += 1;
            let r = account_result(
                &mut view,
                &json!({"kind": "account", "cash": 1000000, "share": "fixed",
                    "operations": [operation("a", 1, 1000000)]}),
            );
            let op = &r["operations"][0];
            let (a, b) = (
                op["alone"]["final_equity"].as_f64().unwrap(),
                op["in_account"]["final_equity"].as_f64().unwrap(),
            );
            if (a - b).abs() > 1e-6 || op["left_out"]["count"] != json!(0) {
                parted.push((
                    k,
                    last,
                    op["alone"]["final_equity"].clone(),
                    op["in_account"]["final_equity"].clone(),
                    op["left_out"]["count"].clone(),
                ));
            }
        }
    }
    assert!(settled >= 20, "{settled} worlds settle a holding");
    assert!(
        parted.is_empty(),
        "{} of {settled} parted from the Preview: {parted:?}",
        parted.len()
    );
}
