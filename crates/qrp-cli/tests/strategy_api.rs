//! The Strategy HTTP API end to end: a dist (binary and a stand-in built screen) is
//! installed into a temporary `QRP_HOME` and started; a small Data Plane is ingested into
//! its data root through `qrp-data`, as the Worker's fetch would. The streamed Preview is
//! compared with the `qrp-strategy` library run on the same Data Plane.

#[path = "common/consent.rs"]
mod consent;

use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use qrp_data::{DataPlane, Date};
use qrp_dsl::{ParamValue, Settings};
use qrp_engine::{Costs, Decimal};
use qrp_strategy::{Definition, PreviewRequest, Threshold};
use serde_json::{Value, json};
use tempfile::TempDir;

mod common;
use common::script_form;

struct Env {
    dir: TempDir,
    port: u16,
}

impl Env {
    fn start() -> Env {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let env = Env {
            dir: consent::agreed_home(),
            port,
        };
        let dist = env.dir.path().join("dist");
        fs::create_dir_all(dist.join("web")).unwrap();
        fs::copy(
            env!("CARGO_BIN_EXE_quantsdig"),
            dist.join(format!("quantsdig{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
        fs::write(dist.join("BUILD_ID"), "a\n").unwrap();
        fs::write(
            dist.join("web/index.html"),
            "<!doctype html><title>QuantsDig</title>",
        )
        .unwrap();
        env.qrp(&["install", dist.to_str().unwrap()]);
        env.qrp(&["start"]);
        env
    }

    fn data_root(&self) -> PathBuf {
        self.dir.path().join("home/data")
    }

    fn qrp(&self, args: &[&str]) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_quantsdig"))
            .args(args)
            .env("QRP_HOME", self.dir.path().join("home"))
            .env("QRP_PORT", self.port.to_string())
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "qrp {args:?}: {text}");
        text
    }

    /// Sends a request as the screen does; the open connection. The screen puts the saved
    /// Settings' values in the fields that decide what a run may buy and always sends them
    /// (the Service reads none of them from the Settings), so a body for one of those runs
    /// gets the three the same way unless it names them (and `max_positions` as null). [`Env::send_exact`] sends as written.
    fn send(&self, method: &str, path: &str, body: Option<Value>) -> TcpStream {
        const RUNS: [&str; 5] = [
            "/api/strategies/preview",
            "/api/strategies/today",
            "/api/tradings",
            "/api/operations",
            "/api/practices",
        ];
        let body = match body {
            Some(Value::Object(mut map)) if method == "POST" && RUNS.contains(&path) => {
                let context = {
                    let mut stream = self.send_exact("GET", "/api/features/context", None);
                    let mut response = String::new();
                    stream.read_to_string(&mut response).unwrap();
                    let (_, text) = response.split_once("\r\n\r\n").unwrap();
                    serde_json::from_str::<Value>(text).unwrap()
                };
                let settings = &context["settings"];
                for key in [
                    "target_gross_budget_jpy",
                    "minimum_purchasable_lots",
                    "budget_follows_cash",
                ] {
                    if map.get(key).is_none_or(Value::is_null) && !settings[key].is_null() {
                        map.insert(key.into(), settings[key].clone());
                    }
                }
                // The holding limit is the run's own and is not in the Settings: no limit
                // unless the body names one.
                map.entry("max_positions").or_insert(Value::Null);
                // An operation also names the most one instrument may cost: none unless named.
                if path == "/api/operations" {
                    map.entry("position_budget").or_insert(Value::Null);
                }
                Some(Value::Object(map))
            }
            other => other,
        };
        self.send_exact(method, path, body)
    }

    fn send_exact(&self, method: &str, path: &str, body: Option<Value>) -> TcpStream {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(120)))
            .unwrap();
        let (headers, body) = match body {
            Some(body) => (
                "Content-Type: application/json\r\n",
                script_form(body).to_string(),
            ),
            None => ("", String::new()),
        };
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.port,
            body.len()
        )
        .unwrap();
        stream
    }

    /// The status, the content type and the body text.
    fn raw(&self, method: &str, path: &str, body: Option<Value>) -> (u16, String, String) {
        let mut stream = self.send(method, path, body);
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        let content_type = head
            .lines()
            .find_map(|l| l.strip_prefix("Content-Type: "))
            .unwrap_or_default()
            .to_owned();
        (status, content_type, body.to_owned())
    }

    fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let (status, _, body) = self.raw(method, path, body);
        (status, serde_json::from_str(&body).unwrap())
    }

    fn ok(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, value) = self.call(method, path, body);
        assert!(
            (200..300).contains(&status),
            "{method} {path}: {status} {value}"
        );
        value
    }

    fn refused(&self, method: &str, path: &str, body: Value, status: u16, code: &str) -> Value {
        let (got, value) = self.call(method, path, Some(body));
        assert_eq!(
            (got, value["error"]["code"].as_str()),
            (status, Some(code)),
            "{value}"
        );
        value
    }

    /// A streamed Preview: its NDJSON events.
    fn preview(&self, body: Value) -> Vec<Value> {
        let (status, content_type, text) = self.raw("POST", "/api/strategies/preview", Some(body));
        assert_eq!(status, 200, "{text}");
        assert_eq!(content_type, "application/x-ndjson");
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = Command::new(env!("CARGO_BIN_EXE_quantsdig"))
            .arg("stop")
            .env("QRP_HOME", self.dir.path().join("home"))
            .output();
    }
}

const CODES: [&str; 6] = ["72030", "67580", "99840", "83060", "94320", "40630"];

/// Weekday sessions of 2024-01-01..=2024-03-29; six instruments priced and classified
/// every session, with closes that rise and fall by several percent; USD/JPY with one
/// missing observation.
fn ingest(data_root: &std::path::Path) -> Vec<Date> {
    let mut calendar = Vec::new();
    let mut d = Date::parse("2024-01-01").unwrap();
    while d <= Date::parse("2024-03-29").unwrap() {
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
    for (k, session) in sessions.iter().enumerate() {
        for (i, code) in CODES.iter().enumerate() {
            let close = 1000.0 + (i * 100) as f64 + ((k * 7 + i * 3) % 11) as f64 * 10.0;
            let open = close - 5.0;
            bars.push(json!({"Date": session.to_string(), "Code": code, "O": open,
                             "H": close, "L": open, "C": close, "Vo": 1000.0, "AdjFactor": 1.0}));
            master.push(
                json!({"Date": session.to_string(), "Code": code, "CoName": format!("会社{i}"),
                               "S33": "3700", "S33Nm": "業種", "Mkt": "0111", "ProdCat": "011"}),
            );
        }
    }
    let plane = DataPlane::new(data_root);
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
    ingest.publish().unwrap();
    sessions
}

const DECLARATIONS: &str = "$p:14\nimport primary jquants.equity.daily as s";
/// Case-B-like: a linear score of an RSI built on Wilder means, threshold 0.4.
const ENTRY: &str = "linear_score(100 - 100 / (1 + wilder_mean(clip(difference(s.close), 0, 100000), $p, start=\"2024-01-02T00:00:00Z\")
  / wilder_mean(clip(-difference(s.close), 0, 100000), $p, start=\"2024-01-02T00:00:00Z\")), 0, 100)";
const EXIT: &str = "pct_change(s.close, 1) < -0.02";

fn definition() -> Value {
    json!({"declarations": DECLARATIONS, "entry": ENTRY, "exit": EXIT, "entry_threshold": 0.4})
}

#[test]
fn analyze_save_preview_details_and_instrument() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let (from, to) = (
        sessions[20].to_string(),
        sessions[sessions.len() - 1].to_string(),
    );

    // The editor's analysis: diagnostics by role, threshold, parameters, outlines, draft.
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(definition()));
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert_eq!(
        analysis["parameters"],
        json!([{"name": "p", "kind": "Int", "default": 14}])
    );
    assert_eq!(analysis["imports"][0]["asset_id"], "jquants.equity.daily");
    assert_eq!(analysis["imports"][0]["primary"], true);
    assert_eq!(analysis["outlines"]["entry"]["label"], "linear_score");
    // The spans are in the script the screen sent.
    let script = script_form(definition())["script"]
        .as_str()
        .unwrap()
        .to_owned();
    let entry_at = script[..script.find("score = ").unwrap() + "score = ".len()]
        .chars()
        .count();
    assert_eq!(analysis["outlines"]["entry"]["span"]["start"], entry_at);
    assert_eq!(analysis["outlines"]["exit"]["label"], "<");
    assert_eq!(analysis["entry_threshold"], 0.4);
    assert!(
        analysis["draft"]["name"]
            .as_str()
            .unwrap()
            .starts_with("linear_score")
    );
    let broken = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(
            json!({"declarations": "$q:1\nimport primary jquants.equity.daily as s",
                    "entry": "linear_score(s.nothing, 0, 1)", "exit": "", "entry_threshold": null}),
        ),
    );
    let roles: Vec<(Value, Value)> = broken["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["role"].clone(), d["code"].clone()))
        .collect();
    assert!(
        roles.contains(&(json!("entry"), json!("DSL_UNKNOWN_ASSET_FIELD"))),
        "{roles:?}"
    );
    assert!(
        roles.contains(&(json!("exit"), json!("DSL_EMPTY_EXPRESSION"))),
        "{roles:?}"
    );
    let entry_error = broken["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["role"] == "entry")
        .unwrap();
    // The span is in the script, at the unknown field.
    let broken_script = script_form(
        json!({"declarations": "$q:1\nimport primary jquants.equity.daily as s",
        "entry": "linear_score(s.nothing, 0, 1)", "exit": "", "entry_threshold": null}),
    )["script"]
        .as_str()
        .unwrap()
        .to_owned();
    let nothing_at = broken_script[..broken_script.find("linear_score(s.nothing").unwrap()]
        .chars()
        .count()
        + 13;
    assert_eq!(entry_error["span"]["start"], nothing_at);
    // Help is the 分析指標 Help, with the asset each interface is imported as.
    let help = env.ok("GET", "/api/features/help", None);
    assert_eq!(help["interfaces"][0]["asset_id"], "jquants.equity.daily");
    // ... and the calls of a script with their named arguments (the editor completes them from here).
    let statements: Vec<&str> = help["script"]["statements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        statements,
        [
            "entry",
            "exit",
            "exit_held",
            "exit1",
            "exit2",
            "exit3",
            "exit4",
            "select",
            "universe",
            "chart"
        ]
    );
    assert_eq!(
        help["script"]["statements"][0]["args"][1]["name"],
        "threshold"
    );

    // Save: a confirmation, a name and a definition that checks are required.
    let mut save = definition();
    save["name"] = json!("RSIで購入");
    save["description"] = json!("Case B相当");
    env.refused(
        "POST",
        "/api/strategies",
        save.clone(),
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
    );
    save["human_confirmed"] = json!(true);
    let mut unnamed = save.clone();
    unnamed["name"] = json!(" ");
    env.refused("POST", "/api/strategies", unnamed, 400, "INVALID_STRATEGY");
    let mut unbounded = save.clone();
    unbounded["entry"] = json!("s.close");
    env.refused(
        "POST",
        "/api/strategies",
        unbounded,
        400,
        "STRATEGY_ENTRY_SCORE",
    );
    let saved = env.ok("POST", "/api/strategies", Some(save.clone()));
    assert_eq!(saved, json!({"strategy_id": "s1", "version": 1}));
    let mut second = save.clone();
    second["strategy_id"] = json!("s1");
    second["entry_threshold"] = json!("$th");
    second["declarations"] = json!(format!("$th:0.4\n{DECLARATIONS}"));
    assert_eq!(
        env.ok("POST", "/api/strategies", Some(second))["version"],
        2
    );
    let listed = env.ok("GET", "/api/strategies", None);
    let versions = listed["strategies"][0]["versions"].as_array().unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0]["name"], "RSIで購入");
    assert_eq!(versions[0]["description"], "RSIで購入\nCase B相当");
    assert!(
        versions[1]["script"]
            .as_str()
            .unwrap()
            .contains("threshold = $th")
    );
    // No version is known to have had a holding limit before it became the run's.
    assert!(versions[0].get("former_max_positions").is_none());
    // The record of the removed values tells the limit version 1 was saved with (the screens
    // start the run's limit from it, not from their own).
    let strategy_id = listed["strategies"][0]["strategy_id"].as_str().unwrap();
    fs::write(
        env.data_root().join("strategies/removed_slots.ndjson"),
        format!("{{\"strategy_id\":\"{strategy_id}\",\"version\":1,\"max_positions\":1}}\n"),
    )
    .unwrap();
    let listed = env.ok("GET", "/api/strategies", None);
    let versions = listed["strategies"][0]["versions"].as_array().unwrap();
    assert_eq!(versions[0]["former_max_positions"], 1);
    assert!(versions[1].get("former_max_positions").is_none());

    // Preview conditions: Settings, explicit costs and the exact parameter binding.
    let request = json!({"definition": definition(), "parameters": {"p": 14}, "from": from, "to": to,
                         "initial_cash": "1000000", "commission_rate": 0.001, "slippage_bps": 5});
    env.refused(
        "POST",
        "/api/strategies/preview",
        request.clone(),
        400,
        "RUN_CONDITIONS_REQUIRED",
    );
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let mut no_cost = request.clone();
    no_cost["slippage_bps"] = Value::Null;
    env.refused(
        "POST",
        "/api/strategies/preview",
        no_cost,
        400,
        "PREVIEW_CONDITION_REQUIRED",
    );
    let mut unbound = request.clone();
    unbound["parameters"] = json!({});
    env.refused(
        "POST",
        "/api/strategies/preview",
        unbound,
        400,
        "DSL_PARAMETER_BINDING_REQUIRED",
    );
    let mut float = request.clone();
    float["parameters"] = json!({"p": 14.5});
    let refused = env.refused(
        "POST",
        "/api/strategies/preview",
        float,
        400,
        "DSL_PARAMETER_TYPE",
    );
    assert!(refused["error"]["diagnostics"].as_array().is_some());
    let mut empty = request.clone();
    empty["from"] = json!("2024-03-30");
    empty["to"] = json!("2024-03-31");
    env.refused(
        "POST",
        "/api/strategies/preview",
        empty,
        400,
        "PRIMARY_POPULATION_PERIOD_EMPTY",
    );

    // The stream: started, one day per observation day, complete.
    let events = env.preview(request.clone());
    assert_eq!(events[0]["event"], "started");
    let preview_id = events[0]["preview_id"].as_str().unwrap().to_owned();
    let days: Vec<&Value> = events.iter().filter(|e| e["event"] == "day").collect();
    let total = sessions.len() - 20;
    assert_eq!(days.len(), total);
    for (k, day) in days.iter().enumerate() {
        assert_eq!(day["day_index"], k + 1);
        assert_eq!(day["total_days"], total);
    }
    let complete = events.last().unwrap();
    assert_eq!(complete["event"], "complete", "{complete}");
    assert_eq!(complete["preview_id"], preview_id.as_str());
    let fills = complete["counts"]["fills"].as_u64().unwrap();
    assert!(fills > 0, "{complete}");
    assert_eq!(
        complete["result"]["equity_curve"].as_array().unwrap().len(),
        total
    );
    assert_eq!(complete["request"]["initial_cash"], "1000000");
    assert!(complete["result"]["total_return"].is_number());

    // The same request through the library on the same Data Plane gives the same result.
    let view = DataPlane::new(&env.data_root()).open_view().unwrap();
    let library_area = tempfile::tempdir().unwrap();
    let mut library_days = Vec::new();
    let summary = qrp_strategy::preview(
        &view,
        &Definition {
            chart_reads: Vec::new(),
            exit_held: None,
            selection: None,
            exit_signal: None,
            exit_threshold: None,
            declarations: DECLARATIONS.into(),
            filter: None,
            entry: ENTRY.into(),
            exit: EXIT.into(),
            exit1: None,
            entry_threshold: Threshold::Value(0.4),
            exit1_ratio: None,
            exit_more_ratios: Vec::new(),
        },
        &[("p", ParamValue::Int(14))],
        &PreviewRequest {
            holding: Default::default(),
            from: Date::parse(&from).unwrap(),
            to: Date::parse(&to).unwrap(),
            initial_cash: Decimal::from(1_000_000),
            costs: Costs {
                commission_rate: 0.001,
                slippage_bps: 5.0,
                withholding_tax: false,
            },
            settings: Settings {
                target_gross_budget_jpy: 1_000_000,
                minimum_purchasable_lots: 1,
            },
            sizing: qrp_strategy::providers::TACHIBANA,
            provider: qrp_strategy::providers::Provider::Rate,
            record_volume: false,
        },
        library_area.path(),
        |event| {
            library_days.push(json!({
                "equity": event.equity,
                "fills": event.fills,
                "decision_time": event.decision_time,
            }));
            ControlFlow::Continue(())
        },
    )
    .unwrap();
    for (api, library) in days.iter().zip(&library_days) {
        assert_eq!(api["equity"], library["equity"]);
        assert_eq!(api["fills"], library["fills"]);
        assert_eq!(api["decision_time"], library["decision_time"]);
    }
    // The library's values as the stream sends them (written, then read as JSON).
    let sent = |v: &Value| serde_json::from_str::<Value>(&v.to_string()).unwrap();
    assert_eq!(complete["counts"], sent(&json!(summary.counts)));
    assert_eq!(
        complete["result"]["final_equity"],
        sent(&json!(summary.result.final_equity))
    );
    assert_eq!(
        complete["result"]["maximum_drawdown"],
        sent(&json!(summary.result.maximum_drawdown))
    );
    assert_eq!(
        complete["result"]["maximum_drawdown_trough"],
        sent(&json!(summary.result.maximum_drawdown_trough))
    );
    assert_eq!(
        complete["result"]["drawdowns"],
        sent(&json!(summary.result.drawdowns))
    );
    assert_eq!(
        complete["result"]["years"],
        sent(&json!(summary.result.years))
    );

    // Detail tables, 50 rows a page, filtered.
    let page = env.ok(
        "POST",
        "/api/strategies/preview/details",
        Some(json!({"preview_id": preview_id, "kind": "decisions", "page": 0})),
    );
    assert_eq!(page["total"], total * CODES.len());
    assert_eq!(page["rows"].as_array().unwrap().len(), 50);
    assert_eq!(page["page_rows"], 50);
    let row = &page["rows"][0];
    assert_eq!(row["observation_day"], from.as_str());
    assert_eq!(row["qualification"], "QUALIFIED");
    assert!(row["entry"].get("value").is_some());
    let trades = env.ok(
        "POST",
        "/api/strategies/preview/details",
        Some(json!({"preview_id": preview_id, "kind": "trades"})),
    );
    assert_eq!(trades["total"], fills);
    let instrument = trades["rows"][0]["instrument_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let filtered = env.ok(
        "POST",
        "/api/strategies/preview/details",
        Some(
            json!({"preview_id": preview_id, "kind": "decisions", "instrument_id": instrument,
                    "from": from, "to": from}),
        ),
    );
    assert_eq!(filtered["total"], 1);
    let orders = env.ok(
        "POST",
        "/api/strategies/preview/details",
        Some(json!({"preview_id": preview_id, "kind": "orders", "status": "FILLED"})),
    );
    assert_eq!(orders["total"], complete["counts"]["orders"]["FILLED"]);
    // A page of another size, and the rows in the order of a column: every row is put in
    // order before the page is cut, rows of the same value keep the table's own order, and
    // the pages together are every row once.
    let details = |body: Value| env.ok("POST", "/api/strategies/preview/details", Some(body));
    let all = details(json!({"preview_id": preview_id, "kind": "trades", "page_rows": 10000}));
    let all_rows = all["rows"].as_array().unwrap().clone();
    assert_eq!(all["page_rows"], 10000);
    assert_eq!(all_rows.len() as u64, fills);
    let mut expected = all_rows.clone();
    expected.sort_by(|a, b| {
        let price = |row: &Value| row["price"].as_f64().unwrap();
        price(b).total_cmp(&price(a))
    });
    let mut sorted = Vec::new();
    for page in 0.. {
        let answer = details(
            json!({"preview_id": preview_id, "kind": "trades", "page": page,
            "page_rows": 7, "sort": {"key": "price", "desc": true}}),
        );
        assert_eq!(answer["total"], fills);
        assert_eq!(answer["page_rows"], 7);
        assert_eq!(answer["sort"], json!({"key": "price", "desc": true}));
        let rows = answer["rows"].as_array().unwrap().clone();
        if rows.is_empty() {
            break;
        }
        sorted.extend(rows);
    }
    assert_eq!(sorted, expected);
    let by_name = details(json!({"preview_id": preview_id, "kind": "instruments",
        "sort": {"key": "instrument_id"}}));
    let names: Vec<&str> = by_name["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["instrument_id"].as_str().unwrap())
        .collect();
    assert!(names.is_sorted(), "{names:?}");
    assert!(by_name.get("total_change").is_some());
    for refused in [
        json!({"kind": "trades", "sort": {"key": "no_such_column"}}),
        json!({"kind": "decisions", "sort": {"key": "instrument_id"}}),
        json!({"kind": "trades", "sort": {"key": "price", "desc": "yes"}}),
        json!({"kind": "trades", "page_rows": 0}),
        json!({"kind": "trades", "page_rows": 10001}),
    ] {
        let mut body = refused;
        body["preview_id"] = json!(preview_id);
        let (status, answer) = env.call("POST", "/api/strategies/preview/details", Some(body));
        assert_eq!(status, 400, "{answer}");
        assert_eq!(answer["error"]["code"], "INVALID_DETAILS");
    }
    // The volume records: one per BUY of a session with a volume, as facts.
    let limits = env.ok(
        "POST",
        "/api/strategies/preview/details",
        Some(json!({"preview_id": preview_id, "kind": "volume_limits"})),
    );
    assert_eq!(limits["recorded"], true, "{limits}");
    assert_eq!(limits["kind"], "volume_limits");
    if let Some(row) = limits["rows"].get(0) {
        for key in [
            "order_id",
            "instrument_id",
            "day",
            "quantity_before",
            "quantity_filled",
            "session_volume",
            "unit",
            "fill_price",
        ] {
            assert!(row.get(key).is_some(), "{key}: {row}");
        }
    }
    for kind in ["contributions", "holdings"] {
        env.ok(
            "POST",
            "/api/strategies/preview/details",
            Some(json!({"preview_id": preview_id, "kind": kind})),
        );
    }
    // A page far past the end is an empty page, not a failed request (page × 50 overflowed).
    for kind in [
        "decisions",
        "trades",
        "orders",
        "contributions",
        "holdings",
        "instruments",
    ] {
        let past = env.ok(
            "POST",
            "/api/strategies/preview/details",
            Some(json!({"preview_id": preview_id, "kind": kind, "page": u64::MAX})),
        );
        assert_eq!(
            past["rows"].as_array().map(Vec::len),
            Some(0),
            "{kind}: {past}"
        );
    }
    env.refused(
        "POST",
        "/api/strategies/preview/details",
        json!({"preview_id": preview_id, "kind": "nothing"}),
        400,
        "INVALID_DETAILS",
    );
    let candidates = env.ok(
        "POST",
        "/api/strategies/preview/details",
        Some(json!({"preview_id": preview_id, "kind": "decisions", "outcome": "CANDIDATE"})),
    );
    assert!(candidates["total"].as_u64().unwrap() > 0);
    assert!(
        candidates["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["outcome"] == "CANDIDATE")
    );
    env.refused(
        "POST",
        "/api/strategies/preview/details",
        json!({"preview_id": preview_id, "kind": "decisions", "outcome": "BOUGHT"}),
        400,
        "INVALID_DETAILS",
    );

    // The instrument view: its decisions, fills and closes around the period.
    let view_of = env.ok(
        "POST",
        "/api/strategies/preview/instrument",
        Some(json!({"preview_id": preview_id, "instrument_id": instrument})),
    );
    assert_eq!(view_of["decisions"].as_array().unwrap().len(), total);
    assert_eq!(view_of["decisions_truncated"], false);
    assert!(!view_of["fills"].as_array().unwrap().is_empty());
    // 20 sessions before the period exist (fewer than 30); none after it.
    assert_eq!(view_of["prices"].as_array().unwrap().len(), sessions.len());
    for bar in view_of["prices"].as_array().unwrap() {
        let (high, low) = (bar["high"].as_f64().unwrap(), bar["low"].as_f64().unwrap());
        for side in ["open", "close"] {
            let price = bar[side].as_f64().unwrap();
            assert!(low <= price && price <= high, "{bar}");
        }
    }
    assert_eq!(view_of["splits"], json!([]));
    assert_eq!(
        view_of["name"],
        format!(
            "会社{}",
            CODES
                .iter()
                .position(|c| format!("JP_{}", &c[..4]) == instrument)
                .unwrap()
        )
    );

    // The same instrument alone, from the Entry and the Exit: its days and trades.
    let trace_request = json!({
        "definition": request["definition"], "parameters": request["parameters"],
        "from": request["from"], "to": request["to"], "instrument_id": instrument,
        "commission_rate": 0, "slippage_bps": 0,
    });
    let traced = env.ok(
        "POST",
        "/api/strategies/preview/trace",
        Some(trace_request.clone()),
    );
    assert_eq!(traced["instrument_id"], instrument);
    assert_eq!(traced["name"], view_of["name"]);
    let days = traced["days"]["date"].as_array().unwrap().len();
    assert!(days > 0);
    for column in [
        "close",
        "adj_open",
        "adj_high",
        "adj_low",
        "adj_close",
        "adj_volume",
        "signal",
        "condition",
        "qualified",
    ] {
        assert_eq!(traced["days"][column].as_array().unwrap().len(), days);
    }
    let adjusted = |column: &str, day: usize| traced["days"][column][day].as_f64().unwrap();
    for day in 0..days {
        for side in ["adj_open", "adj_close"] {
            assert!(adjusted("adj_low", day) <= adjusted(side, day));
            assert!(adjusted(side, day) <= adjusted("adj_high", day));
        }
    }
    // Every instrument alone: the histogram counts each traded instrument once.
    let mut overview_request = trace_request.clone();
    overview_request
        .as_object_mut()
        .unwrap()
        .remove("instrument_id");
    let overview = env.ok(
        "POST",
        "/api/strategies/preview/overview",
        Some(overview_request.clone()),
    );
    let binned: u64 = overview["e"]["histogram"]
        .as_array()
        .unwrap()
        .iter()
        .map(|bin| bin["count"].as_u64().unwrap())
        .sum();
    assert_eq!(binned, overview["instruments"]["traded"].as_u64().unwrap());
    // The instruments with a buy, which the screen steps through: one id per traded instrument,
    // in order, and the instrument just traced above is among them when it traded.
    let entered = overview["entered"].as_array().unwrap();
    assert_eq!(
        entered.len() as u64,
        overview["instruments"]["traded"].as_u64().unwrap()
    );
    assert!(entered.windows(2).all(|w| w[0].as_str() < w[1].as_str()));
    assert_eq!(
        entered
            .iter()
            .any(|id| id.as_str() == Some(instrument.as_str())),
        !traced["trades"].as_array().unwrap().is_empty()
    );
    overview_request.as_object_mut().unwrap().remove("from");
    env.refused(
        "POST",
        "/api/strategies/preview/overview",
        overview_request,
        400,
        "INVALID_TRACE",
    );
    // Without a Signal the Condition alone decides: the same trades as a Signal of 1 under it.
    let mut only_condition = trace_request.clone();
    only_condition["parameters"] = json!({});
    only_condition["definition"]["declarations"] =
        json!("import primary jquants.equity.daily as s");
    only_condition["definition"]["filter"] = json!("s.close > 0");
    only_condition["definition"]["exit"] = json!("s.close < 1");
    let mut constant = only_condition.clone();
    only_condition["definition"]["entry"] = json!("");
    only_condition["definition"]
        .as_object_mut()
        .unwrap()
        .remove("entry_threshold");
    constant["definition"]["entry"] = json!("digital_score(s.close, 0, 1e9)");
    constant["definition"]["entry_threshold"] = json!(1);
    let without = env.ok(
        "POST",
        "/api/strategies/preview/trace",
        Some(only_condition.clone()),
    );
    let with = env.ok("POST", "/api/strategies/preview/trace", Some(constant));
    assert_eq!(without["trades"], with["trades"]);
    assert_eq!(without["threshold"], json!(1.0));
    // `parts: true` says which terms of the Condition and of the Exit held, day by day.
    assert!(without.get("parts").is_none());
    let mut parted = only_condition.clone();
    parted["definition"]["filter"] = json!("s.close > 0 & s.close < 1e9");
    parted["definition"]["exit"] = json!("s.close < 1 | position.bars_held >= 3");
    parted["parts"] = json!(true);
    let told = env.ok(
        "POST",
        "/api/strategies/preview/trace",
        Some(parted.clone()),
    );
    let days = told["days"]["date"].as_array().unwrap().len();
    for role in ["condition", "exit"] {
        let terms = told["parts"][role].as_array().unwrap();
        assert_eq!(terms.len(), 2, "{role}");
        for term in terms {
            assert_eq!(term["days"].as_str().unwrap().len(), days, "{role}");
        }
    }
    assert_eq!(told["parts"]["condition"][0]["text"], "s.close > 0");
    assert_eq!(told["parts"]["exit"][1]["text"], "position.bars_held >= 3");
    parted["parts"] = json!("yes");
    env.refused(
        "POST",
        "/api/strategies/preview/trace",
        parted,
        400,
        "INVALID_TRACE",
    );
    let analyzed = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(only_condition["definition"].clone()),
    );
    assert_eq!(analyzed["diagnostics"], json!([]));
    assert!(analyzed["outlines"].get("entry").is_none());
    let mut unknown = trace_request.clone();
    unknown["instrument_id"] = json!("JP_0000");
    env.refused(
        "POST",
        "/api/strategies/preview/trace",
        unknown,
        404,
        "QQL_UNKNOWN_CODE",
    );
    let mut no_period = trace_request;
    no_period.as_object_mut().unwrap().remove("from");
    env.refused(
        "POST",
        "/api/strategies/preview/trace",
        no_period,
        400,
        "INVALID_TRACE",
    );

    // The instrument picker: by code (4 or 5 digits, `JP_`) and by name.
    let by_code = env.ok(
        "POST",
        "/api/strategies/instruments/search",
        Some(json!({"query": &instrument[3..]})),
    );
    assert_eq!(by_code["instruments"][0]["instrument_id"], instrument);
    assert_eq!(by_code["instruments"][0]["name"], view_of["name"]);
    let by_id = env.ok(
        "POST",
        "/api/strategies/instruments/search",
        Some(json!({"query": instrument.to_lowercase()})),
    );
    assert_eq!(by_id["instruments"][0]["instrument_id"], instrument);
    let full_width: String = instrument[3..]
        .chars()
        .map(|c| char::from_u32(c as u32 + 0xFEE0).unwrap())
        .collect();
    let by_full_width = env.ok(
        "POST",
        "/api/strategies/instruments/search",
        Some(json!({"query": full_width})),
    );
    assert_eq!(by_full_width["instruments"][0]["instrument_id"], instrument);
    let by_name = env.ok(
        "POST",
        "/api/strategies/instruments/search",
        Some(json!({"query": view_of["name"], "limit": 1})),
    );
    assert_eq!(by_name["instruments"][0]["instrument_id"], instrument);
    let none = env.ok(
        "POST",
        "/api/strategies/instruments/search",
        Some(json!({"query": "ない銘柄"})),
    );
    assert_eq!(none["instruments"], json!([]));
    env.refused(
        "POST",
        "/api/strategies/instruments/search",
        json!({"limit": 5}),
        400,
        "INVALID_SEARCH",
    );

    // A saved version previews by id; the area of the previous Preview stays readable,
    // older ones go.
    let mut saved_request = request.clone();
    saved_request.as_object_mut().unwrap().remove("definition");
    saved_request["strategy_id"] = json!("s1");
    saved_request["version"] = json!(2);
    saved_request["parameters"] = json!({"p": 14, "th": 0.4});
    let again = env.preview(saved_request.clone());
    let second_id = again[0]["preview_id"].as_str().unwrap().to_owned();
    assert_eq!(again.last().unwrap()["result"], complete["result"]);
    env.ok(
        "POST",
        "/api/strategies/preview/details",
        Some(json!({"preview_id": preview_id, "kind": "trades"})),
    );
    env.preview(saved_request);
    env.refused(
        "POST",
        "/api/strategies/preview/details",
        json!({"preview_id": preview_id, "kind": "trades"}),
        409,
        "PREVIEW_EXPIRED",
    );

    // Each Preview wrote one structured log line.
    let log = fs::read_to_string(env.dir.path().join("home/logs/service.log")).unwrap();
    let line = log
        .lines()
        .find(|l| l.contains("\"event\":\"strategy_preview\""))
        .unwrap();
    let parsed: Value = serde_json::from_str(line).unwrap();
    assert_eq!(parsed["outcome"], "OK");
    assert!(parsed["peak_rss_bytes"].as_u64().unwrap() > 0);

    // A restart removes the areas.
    env.qrp(&["stop"]);
    env.qrp(&["start"]);
    env.refused(
        "POST",
        "/api/strategies/preview/details",
        json!({"preview_id": second_id, "kind": "trades"}),
        409,
        "PREVIEW_EXPIRED",
    );
}

#[test]
fn a_client_that_goes_away_leaves_the_service_usable() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let request = json!({"definition": definition(), "parameters": {"p": 14},
                         "from": sessions[20].to_string(), "to": sessions[sessions.len() - 1].to_string(),
                         "initial_cash": "1000000", "commission_rate": 0, "slippage_bps": 0});
    let mut stream = env.send("POST", "/api/strategies/preview", Some(request));
    // Disconnect once the Preview has started: going away during the head would only
    // skip the Preview, which writes no log line.
    let mut seen = Vec::new();
    let mut chunk = [0u8; 256];
    while !String::from_utf8_lossy(&seen).contains("\"event\":\"started\"") {
        let n = stream.read(&mut chunk).unwrap();
        assert!(n > 0, "the stream ended before the Preview started");
        seen.extend_from_slice(&chunk[..n]);
    }
    stream.shutdown(Shutdown::Both).unwrap();
    drop(stream);
    // The Preview ends (cancelled at a day boundary, or complete when it was faster than
    // the disconnect) and the Service stays usable.
    let log_path = env.dir.path().join("home/logs/service.log");
    let mut cancelled = false;
    for _ in 0..100 {
        let log = fs::read_to_string(&log_path).unwrap_or_default();
        if log.contains("\"event\":\"strategy_preview\"") {
            cancelled =
                log.contains("STRATEGY_PREVIEW_CANCELLED") || log.contains("\"outcome\":\"OK\"");
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(cancelled);
    env.ok("GET", "/api/strategies", None);
}

#[test]
fn parameter_sets_run_as_one_sweep_with_the_results_of_single_runs() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let request = json!({"definition": definition(), "from": sessions[20].to_string(),
                         "to": sessions[sessions.len() - 1].to_string(),
                         "initial_cash": "1000000", "commission_rate": 0.001, "slippage_bps": 5});
    let with = |key: &str, value: Value| {
        let mut body = request.clone();
        body[key] = value;
        body
    };
    // A single run's events without its preview id, as a sweep set's are compared.
    let single = |p: i64| -> Vec<Value> {
        env.preview(with("parameters", json!({"p": p})))
            .into_iter()
            .skip(1)
            .map(|mut e| {
                e.as_object_mut().unwrap().remove("preview_id");
                e
            })
            .collect()
    };
    let expected = [single(14), single(7)];

    let events = env.preview(with(
        "parameter_sets",
        json!([{"p": 14}, {"p": 14.5}, {"p": 7}, {"p": 14}]),
    ));
    let of =
        |set: usize| -> Vec<Value> { events.iter().filter(|e| e["set"] == set).cloned().collect() };
    // Events come set by set, in order.
    let order: Vec<u64> = events.iter().map(|e| e["set"].as_u64().unwrap()).collect();
    assert!(order.windows(2).all(|w| w[0] <= w[1]), "{order:?}");
    let mut ids = Vec::new();
    for (set, expected) in [(0, &expected[0]), (2, &expected[1]), (3, &expected[0])] {
        let mut got = of(set);
        assert_eq!(got[0]["event"], "started");
        ids.push(got[0]["preview_id"].as_str().unwrap().to_owned());
        let got: Vec<Value> = got
            .drain(1..)
            .map(|mut e| {
                let map = e.as_object_mut().unwrap();
                map.remove("preview_id");
                map.remove("set");
                e
            })
            .collect();
        assert_eq!(&got, expected, "set {set}");
    }
    // A set refused by the checks: only its error, as a single request's refusal.
    let refused = of(1);
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0]["event"], "error");
    assert_eq!(refused[0]["status"], 400);
    assert_eq!(refused[0]["error"]["code"], "DSL_PARAMETER_TYPE");
    // Only the 2 newest previews stay readable.
    let details = |id: &str| {
        env.call(
            "POST",
            "/api/strategies/preview/details",
            Some(json!({"preview_id": id, "kind": "trades"})),
        )
        .0
    };
    assert_eq!(details(&ids[0]), 409);
    assert_eq!(details(&ids[1]), 200);
    assert_eq!(details(&ids[2]), 200);

    // Every set refused the same way is that refusal; both forms at once are refused.
    env.refused(
        "POST",
        "/api/strategies/preview",
        with("parameter_sets", json!([{"p": 14.5}, {"p": 1.5}])),
        400,
        "DSL_PARAMETER_TYPE",
    );
    let mut both = with("parameter_sets", json!([{"p": 14}]));
    both["parameters"] = json!({"p": 14});
    env.refused(
        "POST",
        "/api/strategies/preview",
        both,
        400,
        "INVALID_PREVIEW",
    );
    env.refused(
        "POST",
        "/api/strategies/preview",
        with("parameter_sets", json!([])),
        400,
        "INVALID_PARAMETERS",
    );
}

/// Today's judgement (`POST /api/strategies/today`): a saved version's decisions on the last
/// observation day, as the library's `judge` makes them, also while a sweep runs; the log
/// names each job's priority.
#[test]
fn todays_judgement_of_a_saved_strategy() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let mut save = definition();
    save["name"] = json!("RSI");
    save["description"] = json!("RSI");
    save["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(save));
    let today = json!({"strategy_id": saved["strategy_id"], "version": saved["version"]});
    env.refused(
        "POST",
        "/api/strategies/today",
        today.clone(),
        400,
        "RUN_CONDITIONS_REQUIRED",
    );
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let judged = env.ok("POST", "/api/strategies/today", Some(today.clone()));
    let last = sessions[sessions.len() - 1];
    assert_eq!(judged["day"], last.to_string(), "{judged}");
    assert_eq!(judged["parameters"], json!({"p": 14}));
    assert_eq!(judged["entry_threshold"], 0.4);

    // The library's judgement of the same version on the same Data Plane.
    let view = DataPlane::new(&env.data_root()).open_view().unwrap();
    let area = tempfile::tempdir().unwrap();
    let library = Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: DECLARATIONS.into(),
        filter: None,
        entry: ENTRY.into(),
        exit: EXIT.into(),
        exit1: None,
        entry_threshold: Threshold::Value(0.4),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    };
    let settings = Settings {
        target_gross_budget_jpy: 1_000_000,
        minimum_purchasable_lots: 1,
    };
    let expected = qrp_strategy::judge(&view, &library, &[], settings, None, area.path()).unwrap();
    let ids = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["instrument_id"].as_str().unwrap().to_owned())
            .collect()
    };
    let candidates: Vec<String> = expected
        .candidates
        .iter()
        .map(|r| r.instrument_id.clone())
        .collect();
    assert!(!candidates.is_empty(), "{judged}");
    assert_eq!(ids(&judged["candidates"]), candidates);
    assert_eq!(judged["exit_matched"], json!(expected.exits));
    assert_eq!(judged["outcomes"], json!(expected.outcomes));
    // With the budget following the cash, the judgement still takes the saved fixed budget
    // as its cash (the Settings' budget has no cap then), so it is the same here.
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1, "budget_follows_cash": true})),
    );
    let following = env.ok("POST", "/api/strategies/today", Some(today.clone()));
    assert_eq!(following["outcomes"], judged["outcomes"], "{following}");
    assert_eq!(following["candidates"], judged["candidates"]);
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    assert_eq!(
        judged["outcomes"]
            .as_object()
            .unwrap()
            .values()
            .map(|v| v.as_u64().unwrap())
            .sum::<u64>(),
        CODES.len() as u64
    );

    // An override, and the refusals.
    let mut lower = today.clone();
    lower["parameters"] = json!({"p": 5});
    assert_eq!(
        env.ok("POST", "/api/strategies/today", Some(lower))["parameters"],
        json!({"p": 5})
    );
    env.refused(
        "POST",
        "/api/strategies/today",
        json!({"definition": definition()}),
        400,
        "INVALID_TODAY",
    );
    env.refused(
        "POST",
        "/api/strategies/today",
        json!({"strategy_id": "s9", "version": 1}),
        404,
        "STRATEGY_NOT_FOUND",
    );

    // While a sweep runs, the judgement answers the same.
    let sets: Vec<Value> = (2..22).map(|p| json!({"p": p})).collect();
    let sweep = json!({"definition": definition(), "parameter_sets": sets,
                       "from": sessions[5].to_string(), "to": last.to_string(),
                       "initial_cash": "1000000", "commission_rate": 0, "slippage_bps": 0});
    let mut stream = env.send("POST", "/api/strategies/preview", Some(sweep));
    let mut seen = Vec::new();
    let mut chunk = [0u8; 256];
    while !String::from_utf8_lossy(&seen).contains("\"event\":\"started\"") {
        let n = stream.read(&mut chunk).unwrap();
        assert!(n > 0, "the sweep ended before it started");
        seen.extend_from_slice(&chunk[..n]);
    }
    let during = env.ok("POST", "/api/strategies/today", Some(today));
    assert_eq!(during["candidates"], judged["candidates"]);
    stream.read_to_end(&mut seen).unwrap();
    let completed = String::from_utf8_lossy(&seen)
        .matches("\"event\":\"complete\"")
        .count();
    assert_eq!(completed, 20);
    let log = fs::read_to_string(env.dir.path().join("home/logs/service.log")).unwrap();
    assert!(
        log.lines()
            .any(|l| l.contains("\"event\":\"strategy_today\"")
                && l.contains("\"priority\":\"live\"")
                && l.contains("\"queued_ms\"")),
        "{log}"
    );
    assert!(
        log.lines()
            .any(|l| l.contains("\"event\":\"strategy_preview\"")
                && l.contains("\"priority\":\"batch\"")),
        "{log}"
    );
    assert!(log.contains("parallel limit"), "{log}");
}

#[test]
fn the_earliest_period_start_is_the_first_day_a_preview_accepts() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let last = sessions[sessions.len() - 1].to_string();
    let earliest = |definition: Value, parameters: Value| {
        env.ok(
            "POST",
            "/api/strategies/preview/earliest",
            Some(json!({"definition": definition, "parameters": parameters})),
        )["from"]
            .clone()
    };
    // Pointwise roles start on the first day with daily bars.
    let pointwise = json!({"declarations": "import primary jquants.equity.daily as s",
        "entry": "linear_score(s.close, 0, 2000)", "exit": "s.close < 0", "entry_threshold": 0.4});
    assert_eq!(
        earliest(pointwise, json!({})),
        json!(sessions[0].to_string())
    );
    // Case B: Wilder means from the second session, and a 3-day window (here the Filter):
    // two sessions before the start.
    let mut case_b = definition();
    case_b["filter"] = json!("rolling_mean(s.close, 3) > 0");
    assert_eq!(
        earliest(case_b.clone(), json!({"p": 14})),
        json!(sessions[2].to_string())
    );
    // A Preview from that day runs; from the day before it is refused, naming the same day.
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let request = |from: &Date| {
        json!({"definition": case_b, "parameters": {"p": 14}, "from": from.to_string(), "to": last,
               "initial_cash": "1000000", "commission_rate": 0.0, "slippage_bps": 0})
    };
    let events = env.preview(request(&sessions[2]));
    assert_eq!(events.last().unwrap()["event"], "complete");
    let events = env.preview(request(&sessions[1]));
    let refused = events.last().unwrap();
    assert_eq!(refused["event"], "error", "{refused}");
    assert_eq!(refused["error"]["code"], "DSL_INSUFFICIENT_HISTORY");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains(&format!("開始日を{}以後に", sessions[2])),
        "{refused}"
    );
    // A definition or binding a Preview refuses is the same refusal.
    let body = |definition: Value, parameters: Value| json!({"definition": definition, "parameters": parameters});
    env.refused(
        "POST",
        "/api/strategies/preview/earliest",
        body(definition(), json!({})),
        400,
        "DSL_PARAMETER_BINDING_REQUIRED",
    );
    let mut broken = definition();
    broken["entry"] = json!("linear_score(s.nothing, 0, 1)");
    env.refused(
        "POST",
        "/api/strategies/preview/earliest",
        body(broken, json!({"p": 14})),
        400,
        "DSL_UNKNOWN_ASSET_FIELD",
    );
    // A `start` on the first day of a window that needs the day before it: no period
    // start works (the Preview's refusal asks to move the `start`).
    let mut before = definition();
    before["entry"] = json!(ENTRY.replace("2024-01-02", "2024-01-01"));
    assert_eq!(earliest(before, json!({"p": 14})), Value::Null);
}

#[test]
fn the_holding_limit_is_the_runs_and_the_strategy_does_not_keep_it() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    // A Strategy holds no limit: analyzing or saving one that names a limit is refused.
    for key in ["max_positions", "max_position_ratio"] {
        let mut limited = definition();
        limited[key] = json!(5);
        env.refused(
            "POST",
            "/api/strategies/analyze",
            limited.clone(),
            400,
            "STRATEGY_SLOTS_REMOVED",
        );
        limited["name"] = json!("上位5銘柄");
        limited["human_confirmed"] = json!(true);
        env.refused(
            "POST",
            "/api/strategies",
            limited,
            400,
            "STRATEGY_SLOTS_REMOVED",
        );
    }
    // A null limit is the same as none.
    let mut plain = definition();
    plain["max_positions"] = Value::Null;
    plain["name"] = json!("上限なし");
    plain["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(plain));
    let listed = env.ok("GET", "/api/strategies", None);
    let version = &listed["strategies"][0]["versions"][0];
    assert!(version.get("max_positions").is_none(), "{version}");
    assert!(version.get("max_position_ratio").is_none(), "{version}");
    // The run names the limit: a Preview without the key is refused, and the key is checked.
    let run = |extra: Value| {
        let mut body = json!({
            "strategy_id": saved["strategy_id"], "version": saved["version"],
            "parameters": {"p": 14}, "from": sessions[20].to_string(),
            "to": sessions[sessions.len() - 1].to_string(),
            "initial_cash": "1000000", "commission_rate": 0.0, "slippage_bps": 0.0,
            "target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1,
            "budget_follows_cash": false,
        });
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        body
    };
    let exact = |body: Value| {
        let mut stream = env.send_exact("POST", "/api/strategies/preview", Some(body));
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, text) = response.split_once("\r\n\r\n").unwrap();
        let status: u16 = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, text.to_owned())
    };
    let (status, text) = exact(run(json!({})));
    assert_eq!(status, 400, "{text}");
    assert!(
        text.contains("RUN_CONDITIONS_REQUIRED") && text.contains("max_positions"),
        "{text}"
    );
    for bad in [json!(0), json!(2.5), json!("1")] {
        let (status, text) = exact(run(json!({"max_positions": bad})));
        assert_eq!(status, 400, "{text}");
        assert!(text.contains("INVALID_PREVIEW"), "{text}");
    }
    // One holding at a time buys no more than no limit does.
    let fills = |slots: Value| {
        let events = env.preview(run(json!({"max_positions": slots})));
        let complete = events.last().unwrap();
        assert_eq!(complete["event"], "complete", "{complete}");
        complete["counts"]["fills"].as_u64().unwrap()
    };
    assert!(fills(json!(1)) < fills(Value::Null));
}

#[test]
fn the_selection_is_checked_outlined_and_saved_with_the_version() {
    let env = Env::start();
    let mut selected = definition();
    // A score is not a Condition: the diagnostic is the Selection's.
    selected["selection"] = json!("s.close");
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(selected.clone()));
    let roles: Vec<(Value, Value)> = analysis["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["role"].clone(), d["code"].clone()))
        .collect();
    assert_eq!(
        roles,
        vec![(json!("selection"), json!("STRATEGY_CONDITION"))]
    );
    selected["selection"] = json!("s.close <= 1750");
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(selected.clone()));
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert!(
        analysis["outlines"].get("selection").is_some(),
        "{analysis}"
    );
    assert!(
        analysis["draft"]["description"]
            .as_str()
            .unwrap()
            .contains("選別（購入候補の最後の条件）: s.close <= 1750"),
        "{analysis}"
    );
    selected["name"] = json!("価格上限つき");
    selected["human_confirmed"] = json!(true);
    env.ok("POST", "/api/strategies", Some(selected));
    let listed = env.ok("GET", "/api/strategies", None);
    assert!(
        listed["strategies"][0]["versions"][0]["script"]
            .as_str()
            .unwrap()
            .contains("select(s.close <= 1750)")
    );
    // A version without a Selection has no `select` call.
    let mut plain = definition();
    plain["name"] = json!("選別なし");
    plain["human_confirmed"] = json!(true);
    env.ok("POST", "/api/strategies", Some(plain));
    let listed = env.ok("GET", "/api/strategies", None);
    let saved = &listed["strategies"][1]["versions"][0];
    assert!(
        !saved["script"].as_str().unwrap().contains("select("),
        "{saved}"
    );
}

/// The span (in characters) of `value` inside the first `context` of `script`.
fn span_in(script: &str, context: &str, value: &str) -> Value {
    let start =
        script.find(context).expect("in the script") + context.find(value).expect("in the context");
    let at = script[..start].chars().count();
    json!({"start": at, "end": at + value.chars().count()})
}

#[test]
fn a_value_out_of_range_is_shown_on_the_named_argument_that_holds_it() {
    let env = Env::start();
    let head = "import primary jquants.equity.daily as s\n";
    let analyze = |script: &str| {
        env.ok(
            "POST",
            "/api/strategies/analyze",
            Some(json!({"script": script})),
        )
    };
    let only = |analysis: &Value| -> Value {
        let found = analysis["diagnostics"].as_array().unwrap();
        assert_eq!(found.len(), 1, "{analysis}");
        found[0].clone()
    };
    // entry's threshold = 2: the span is the `2`, not the start of the score.
    let script = format!(
        "{head}entry(s.close > 1, score = linear_score(s.close, 0, 100000), threshold = 2)\nexit(s.close < 1)\n"
    );
    let found = only(&analyze(&script));
    assert_eq!(found["code"], "STRATEGY_ENTRY_THRESHOLD_RANGE");
    assert_eq!(found["span"], span_in(&script, "threshold = 2", "2"));
    // exit's threshold: the span is its value, not the start of the signal.
    let script = format!(
        "{head}entry()\nexit(s.close < 1, signal = linear_score(s.close, 0, 100000), threshold = 2)\n"
    );
    let found = only(&analyze(&script));
    assert_eq!(found["code"], "STRATEGY_EXIT_THRESHOLD_RANGE");
    assert_eq!(found["span"], span_in(&script, "threshold = 2", "2"));
    // exit1's ratio = 1.
    let script = format!("{head}entry()\nexit(s.close < 1)\nexit1(s.close > 0, ratio = 1)\n");
    let found = only(&analyze(&script));
    assert_eq!(found["code"], "STRATEGY_EXIT1_RATIO");
    assert_eq!(found["span"], span_in(&script, "ratio = 1", "1"));
}

#[test]
fn an_entry_with_no_score_and_no_condition_buys_every_candidate() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let script = "import primary jquants.equity.daily as s\nentry()\nexit(s.close < 1)\n";
    let analysis = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": script})),
    );
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    let saved = env.ok(
        "POST",
        "/api/strategies",
        Some(json!({
            "name": "全部買い", "description": "全部買い", "script": script,
            "human_confirmed": true,
        })),
    );
    assert!(saved["strategy_id"].is_string(), "{saved}");
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let events = env.preview(json!({
        "definition": {"script": script}, "parameters": {},
        "from": sessions[2].to_string(), "to": sessions[sessions.len() - 1].to_string(),
        "initial_cash": "1000000", "commission_rate": 0.0, "slippage_bps": 0,
    }));
    let complete = events.last().unwrap();
    assert_eq!(complete["event"], "complete", "{complete}");
    // It buys: the candidates are all the instruments with a price.
    assert!(
        complete["decisions"]["buys"]["signals"].as_u64().unwrap() > 0,
        "{complete}"
    );
    assert!(
        complete["counts"]["fills"].as_u64().unwrap() > 0,
        "{complete}"
    );
}

#[test]
fn the_share_exit1_sells_is_checked_and_saved_with_the_version() {
    let env = Env::start();
    let codes = |analysis: &Value| -> Vec<(Value, Value)> {
        analysis["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| (d["role"].clone(), d["code"].clone()))
            .collect()
    };
    let mut staged = definition();
    staged["exit1"] = json!("s.close > 0");
    // 100% is not a first stage, and neither is a share without an exit1.
    staged["exit1_ratio"] = json!(1.0);
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(staged.clone()));
    assert_eq!(
        codes(&analysis),
        vec![(json!("exit1_ratio"), json!("STRATEGY_EXIT1_RATIO"))]
    );
    // A share without conditions for the first stage is no first stage.
    let mut without = script_form(definition());
    without["script"] = json!(format!(
        "{}exit1(ratio = 0.3)\n",
        without["script"].as_str().unwrap()
    ));
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(without));
    assert_eq!(
        codes(&analysis),
        vec![(json!("exit1_ratio"), json!("STRATEGY_EXIT1_RATIO"))]
    );
    // A share that is not a number is refused by the script itself.
    let mut text = script_form(definition());
    text["script"] = json!(format!(
        "{}exit1(s.close > 0, ratio = 30%)\n",
        text["script"].as_str().unwrap()
    ));
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(text));
    assert_eq!(analysis["diagnostics"][0]["code"], "STRATEGY_EXIT1_RATIO");
    staged["exit1_ratio"] = json!(0.3);
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(staged.clone()));
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert!(
        analysis["draft"]["description"]
            .as_str()
            .unwrap()
            .contains("30%売却の条件: s.close > 0"),
        "{analysis}"
    );
    staged["name"] = json!("3割だけ売る");
    staged["human_confirmed"] = json!(true);
    env.ok("POST", "/api/strategies", Some(staged));
    let listed = env.ok("GET", "/api/strategies", None);
    assert!(
        listed["strategies"][0]["versions"][0]["script"]
            .as_str()
            .unwrap()
            .contains("exit1(s.close > 0, ratio = 0.3)")
    );
    // A version without it has no `ratio`, and the default description still says a half.
    let mut plain = definition();
    plain["exit1"] = json!("s.close > 0");
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(plain.clone()));
    assert!(
        analysis["draft"]["description"]
            .as_str()
            .unwrap()
            .contains("半分売却の条件: s.close > 0"),
        "{analysis}"
    );
    plain["name"] = json!("半分");
    plain["human_confirmed"] = json!(true);
    env.ok("POST", "/api/strategies", Some(plain));
    let listed = env.ok("GET", "/api/strategies", None);
    assert!(
        !listed["strategies"][1]["versions"][0]["script"]
            .as_str()
            .unwrap()
            .contains("ratio")
    );
}

#[test]
fn a_paper_trading_runs_from_its_start_to_the_last_day_and_keeps_a_journal() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let mut save = definition();
    save["name"] = json!("RSI");
    save["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(save));
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let from = sessions[20];
    let last = sessions[sessions.len() - 1];
    let create = json!({
        "strategy_id": saved["strategy_id"], "version": saved["version"],
        "parameters": {"p": 14}, "from": from.to_string(), "initial_cash": "1000000",
        "commission_rate": 0.0, "slippage_bps": 10.0,
    });
    env.refused(
        "POST",
        "/api/tradings",
        create.clone(),
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
    );
    let mut confirmed = create.clone();
    confirmed["human_confirmed"] = json!(true);
    let mut unbound = confirmed.clone();
    unbound["parameters"] = json!({});
    env.refused(
        "POST",
        "/api/tradings",
        unbound,
        400,
        "DSL_PARAMETER_BINDING_REQUIRED",
    );
    let created = env.ok("POST", "/api/tradings", Some(confirmed));
    assert_eq!(created["trading_id"], "t1", "{created}");
    assert_eq!(created["name"], "RSI");
    assert_eq!(created["settings"]["target_gross_budget_jpy"], 1_000_000);
    assert_eq!(created["stopped_at"], Value::Null);
    // Advanced at creation: one journal line for the last day.
    let journal = created["journal"].as_array().unwrap();
    assert_eq!(journal.len(), 1);
    assert_eq!(journal[0]["day"], last.to_string());
    assert_eq!(journal[0]["build_id"], "a");

    // The latest result is the Preview of from..=last with the same conditions.
    let events = env.preview(json!({
        "strategy_id": saved["strategy_id"], "version": saved["version"],
        "parameters": {"p": 14}, "from": from.to_string(), "to": last.to_string(),
        "initial_cash": "1000000", "commission_rate": 0.0, "slippage_bps": 10.0,
    }));
    let complete = events.last().unwrap();
    assert_eq!(complete["event"], "complete");
    let latest = &created["latest"];
    assert_eq!(
        latest["result"]["final_equity"],
        complete["result"]["final_equity"]
    );
    assert_eq!(
        latest["result"]["equity_curve"],
        complete["result"]["equity_curve"]
    );
    assert_eq!(latest["counts"], complete["counts"]);
    // The Paper Trading's result carries the same trades as the Preview of the same period.
    assert_eq!(latest["trades"], complete["trades"]);
    assert!(latest["trades"]["closed"].is_u64(), "{latest}");
    // The Preview carries its trades in total (the closed ones, the lots still held and the averages).
    let trades = &complete["trades"];
    assert!(
        trades["closed"].is_u64() && trades["open"].is_u64(),
        "{trades}"
    );
    assert_eq!(journal[0]["equity"], complete["result"]["final_equity"]);
    assert_eq!(
        latest["open_holdings"].as_array().unwrap().len() as u64,
        complete["open_positions"].as_u64().unwrap()
    );

    // Its detail tables come from the Strategy detail API with the trading id.
    let trades = env.ok(
        "POST",
        "/api/strategies/preview/details",
        Some(json!({"trading_id": "t1", "kind": "trades"})),
    );
    assert_eq!(trades["total"], complete["counts"]["fills"]);
    env.refused(
        "POST",
        "/api/strategies/preview/details",
        json!({"trading_id": "t9", "kind": "trades"}),
        404,
        "TRADING_NOT_FOUND",
    );

    let listed = env.ok("GET", "/api/tradings", None);
    assert_eq!(listed["tradings"][0]["last"]["day"], last.to_string());

    env.refused(
        "POST",
        "/api/tradings/t1/stop",
        json!({}),
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
    );
    let stopped = env.ok(
        "POST",
        "/api/tradings/t1/stop",
        Some(json!({"human_confirmed": true})),
    );
    assert!(stopped["stopped_at"].is_string());
    assert_eq!(stopped["journal"].as_array().unwrap().len(), 1);
    let (status, _) = env.call("GET", "/api/tradings/t2", None);
    assert_eq!(status, 404);
}

#[test]
fn a_preview_with_a_provider_charges_its_table_and_a_wrong_provider_is_refused() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let mut save = definition();
    save["name"] = json!("RSI");
    save["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(save));
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let request = |extra: Value| {
        let mut body = json!({
            "strategy_id": saved["strategy_id"], "version": saved["version"],
            "parameters": {"p": 14}, "from": sessions[20].to_string(),
            "to": sessions[sessions.len() - 1].to_string(),
            "initial_cash": "1000000", "slippage_bps": 0.0,
        });
        for (name, value) in extra.as_object().unwrap() {
            body[name] = value.clone();
        }
        body
    };
    // Without a provider the commission rate is required, as before.
    env.refused(
        "POST",
        "/api/strategies/preview",
        request(json!({})),
        400,
        "PREVIEW_CONDITION_REQUIRED",
    );
    env.refused(
        "POST",
        "/api/strategies/preview",
        request(json!({"provider": "SBI", "commission_rate": 0.0})),
        400,
        "INVALID_PROVIDER",
    );
    let rate = env.preview(request(json!({"commission_rate": 0.0})));
    let rate = rate.last().unwrap();
    assert_eq!(rate["request"]["provider"], "RATE");
    // A provider needs no commission rate; its table's fees come out of the equity.
    let moomoo = env.preview(request(json!({"provider": "MOOMOO"})));
    let moomoo = moomoo.last().unwrap();
    assert_eq!(moomoo["request"]["provider"], "MOOMOO");
    assert_eq!(moomoo["request"]["commission_rate"], 0.0);
    assert_eq!(
        moomoo["result"]["final_equity"],
        rate["result"]["final_equity"]
    );
    let tachibana = env.preview(request(json!({"provider": "TACHIBANA"})));
    let tachibana = tachibana.last().unwrap();
    assert_eq!(tachibana["request"]["provider"], "TACHIBANA");
    assert!(
        tachibana["result"]["final_equity"].as_f64().unwrap()
            < rate["result"]["final_equity"].as_f64().unwrap()
    );
}

#[test]
fn a_paper_trading_is_deleted_after_a_confirmation_and_is_gone_from_the_list() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let mut save = definition();
    save["name"] = json!("RSI");
    save["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(save));
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let create = json!({
        "strategy_id": saved["strategy_id"], "version": saved["version"],
        "parameters": {"p": 14}, "from": sessions[20].to_string(), "initial_cash": "1000000",
        "commission_rate": 0.0, "slippage_bps": 10.0, "human_confirmed": true,
    });
    let first = env.ok("POST", "/api/tradings", Some(create.clone()));
    assert_eq!(first["trading_id"], "t1");
    env.refused(
        "POST",
        "/api/tradings/t1/delete",
        json!({}),
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
    );
    let deleted = env.ok(
        "POST",
        "/api/tradings/t1/delete",
        Some(json!({"human_confirmed": true})),
    );
    assert_eq!(deleted["deleted"], "t1");
    assert_eq!(env.ok("GET", "/api/tradings", None)["tradings"], json!([]));
    let (status, _) = env.call("GET", "/api/tradings/t1", None);
    assert_eq!(status, 404);
    env.refused(
        "POST",
        "/api/tradings/t1/delete",
        json!({"human_confirmed": true}),
        404,
        "TRADING_NOT_FOUND",
    );
    // The number is not used again.
    let second = env.ok("POST", "/api/tradings", Some(create));
    assert_eq!(second["trading_id"], "t2");
}

#[test]
fn an_overwrite_hides_the_replaced_version_and_a_delete_takes_its_papers_with_it() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let mut save = definition();
    save["name"] = json!("RSI");
    save["human_confirmed"] = json!(true);
    let first = env.ok("POST", "/api/strategies", Some(save.clone()));
    assert_eq!(
        (first["strategy_id"].as_str(), first["version"].as_u64()),
        (Some("s1"), Some(1))
    );

    // An overwrite names the Strategy it replaces a version of.
    let mut unnamed = save.clone();
    unnamed["overwrite"] = json!(true);
    env.refused("POST", "/api/strategies", unnamed, 400, "INVALID_STRATEGY");
    let mut overwrite = save.clone();
    overwrite["strategy_id"] = json!("s1");
    overwrite["overwrite"] = json!(true);
    overwrite["name"] = json!("RSI改");
    // ...and the version the edit started from.
    env.refused(
        "POST",
        "/api/strategies",
        overwrite.clone(),
        400,
        "INVALID_STRATEGY",
    );
    overwrite["replaces"] = json!(0);
    env.refused(
        "POST",
        "/api/strategies",
        overwrite.clone(),
        400,
        "INVALID_STRATEGY",
    );
    // A save that came after it (version 1 is the latest, the edit started from 2) is not hidden.
    overwrite["replaces"] = json!(2);
    env.refused(
        "POST",
        "/api/strategies",
        overwrite.clone(),
        409,
        "STRATEGY_CHANGED",
    );
    assert!(!env.data_root().join("strategies/s1/2.json").exists());
    overwrite["replaces"] = json!(1);
    let second = env.ok("POST", "/api/strategies", Some(overwrite.clone()));
    assert_eq!(second["version"], 2);
    // The same request again: version 1 is no longer the latest, and version 2 stays shown.
    env.refused(
        "POST",
        "/api/strategies",
        overwrite,
        409,
        "STRATEGY_CHANGED",
    );
    assert!(!env.data_root().join("strategies/s1/2.hidden").exists());
    assert!(!env.data_root().join("strategies/s1/3.json").exists());
    let listed = env.ok("GET", "/api/strategies", None);
    let versions = listed["strategies"][0]["versions"].as_array().unwrap();
    assert_eq!(
        versions
            .iter()
            .map(|v| v["hidden"].as_bool().unwrap())
            .collect::<Vec<_>>(),
        [true, false]
    );
    // The replaced version stays on the disk.
    assert!(env.data_root().join("strategies/s1/1.json").is_file());
    assert!(env.data_root().join("strategies/s1/1.hidden").is_file());

    // A Paper on the replaced version keeps running on it, and goes with the Strategy.
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let create = json!({
        "strategy_id": "s1", "version": 1, "parameters": {"p": 14},
        "from": sessions[20].to_string(), "initial_cash": "1000000",
        "commission_rate": 0.0, "slippage_bps": 10.0, "human_confirmed": true,
    });
    let paper = env.ok("POST", "/api/tradings", Some(create.clone()));
    assert_eq!(
        (paper["trading_id"].as_str(), paper["name"].as_str()),
        (Some("t1"), Some("RSI"))
    );

    env.refused(
        "POST",
        "/api/strategies/s1/delete",
        json!({}),
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
    );
    let deleted = env.ok(
        "POST",
        "/api/strategies/s1/delete",
        Some(json!({"human_confirmed": true})),
    );
    assert_eq!(deleted["deleted_tradings"], json!(["t1"]));
    assert_eq!(
        env.ok("GET", "/api/strategies", None)["strategies"],
        json!([])
    );
    assert_eq!(env.ok("GET", "/api/tradings", None)["tradings"], json!([]));
    let (status, body) = env.call("GET", "/api/tradings/t1", None);
    assert_eq!(
        (status, body["error"]["code"].as_str()),
        (404, Some("TRADING_NOT_FOUND"))
    );
    // Nothing is removed, a deleted Strategy takes no new save or Paper, and an unknown one is 404.
    assert!(env.data_root().join("strategies/s1/2.json").is_file());
    assert!(env.data_root().join("tradings/t1/journal.ndjson").is_file());
    let mut again = save.clone();
    again["strategy_id"] = json!("s1");
    env.refused("POST", "/api/strategies", again, 404, "STRATEGY_NOT_FOUND");
    env.refused("POST", "/api/tradings", create, 404, "STRATEGY_NOT_FOUND");
    env.refused(
        "POST",
        "/api/strategies/s9/delete",
        json!({"human_confirmed": true}),
        404,
        "STRATEGY_NOT_FOUND",
    );
}

#[test]
fn the_budget_option_of_the_settings_lets_a_run_follow_the_cash_and_a_paper_keeps_the_fixed_budget()
{
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let mut save = definition();
    save["name"] = json!("RSI");
    save["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(save));
    // Off when absent: the fixed budget, as before.
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let conditions = json!({
        "strategy_id": saved["strategy_id"], "version": saved["version"],
        "parameters": {"p": 14}, "from": sessions[20].to_string(),
        "to": sessions[sessions.len() - 1].to_string(),
        "initial_cash": "1000000", "commission_rate": 0.0, "slippage_bps": 0.0,
    });
    let fixed = env.preview(conditions.clone());
    assert_eq!(
        fixed.last().unwrap()["request"]["settings"]["target_gross_budget_jpy"],
        1_000_000
    );
    let bad = env.refused(
        "PUT",
        "/api/setup/settings",
        json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1, "budget_follows_cash": "yes"}),
        400,
        "INVALID_SETTINGS",
    );
    let _ = bad;
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1, "budget_follows_cash": true})),
    );
    let context = env.ok("GET", "/api/features/context", None);
    assert_eq!(context["settings"]["target_gross_budget_jpy"], 1_000_000);
    assert_eq!(context["settings"]["budget_follows_cash"], true);
    // A run's candidates have no price cap; the Paper keeps the fixed budget and the option.
    let follows = env.preview(conditions);
    assert_eq!(
        follows.last().unwrap()["request"]["settings"]["target_gross_budget_jpy"].as_u64(),
        Some(u64::MAX)
    );
    let paper = env.ok(
        "POST",
        "/api/tradings",
        Some(json!({
            "strategy_id": saved["strategy_id"], "version": saved["version"],
            "parameters": {"p": 14}, "from": sessions[20].to_string(), "initial_cash": "1000000",
            "commission_rate": 0.0, "slippage_bps": 0.0, "human_confirmed": true,
        })),
    );
    assert_eq!(paper["settings"]["target_gross_budget_jpy"], 1_000_000);
    assert_eq!(paper["settings"]["budget_follows_cash"], true);
}

#[test]
fn the_minimum_lots_are_the_runs_and_the_strategy_does_not_keep_them() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let save = |lots: Option<u64>| {
        let mut body = definition();
        body["name"] = json!("RSI");
        body["human_confirmed"] = json!(true);
        if let Some(lots) = lots {
            // Ignored: the field is not the Strategy's any more (strategy.md 2.1).
            body["minimum_purchasable_lots"] = json!(lots);
        }
        env.ok("POST", "/api/strategies", Some(body))
    };
    let put = |lots: u64| {
        env.ok(
            "PUT",
            "/api/setup/settings",
            Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": lots})),
        )
    };
    put(1);
    let plain = save(None);
    let named = save(Some(3));
    let listed = env.ok("GET", "/api/strategies", None);
    for saved in [&plain, &named] {
        let version = listed["strategies"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["strategy_id"] == saved["strategy_id"])
            .unwrap()["versions"][0]
            .clone();
        assert!(
            version.get("minimum_purchasable_lots").is_none(),
            "{version}"
        );
        let text = fs::read_to_string(
            env.data_root()
                .join("strategies")
                .join(saved["strategy_id"].as_str().unwrap())
                .join("1.json"),
        )
        .unwrap();
        assert!(!text.contains("minimum_purchasable_lots"), "{text}");
    }

    // A Preview reads the Settings' lots, and its own when the request names them.
    put(5);
    let conditions = |saved: &Value, lots: Option<Value>| {
        let mut body = json!({
            "strategy_id": saved["strategy_id"], "version": saved["version"],
            "parameters": {"p": 14}, "from": sessions[20].to_string(),
            "to": sessions[sessions.len() - 1].to_string(),
            "initial_cash": "1000000", "commission_rate": 0.0, "slippage_bps": 0.0,
        });
        if let Some(lots) = lots {
            body["minimum_purchasable_lots"] = lots;
        }
        body
    };
    let lots_of = |body: Value| {
        env.preview(body).last().unwrap()["request"]["settings"]["minimum_purchasable_lots"].clone()
    };
    assert_eq!(lots_of(conditions(&named, None)), 5);
    assert_eq!(lots_of(conditions(&named, Some(json!(2)))), 2);
    assert_eq!(lots_of(conditions(&named, Some(Value::Null))), 5);
    // The definition being edited: the same.
    let mut edited = json!({
        "definition": definition(), "parameters": {"p": 14}, "from": sessions[20].to_string(),
        "to": sessions[sessions.len() - 1].to_string(),
        "initial_cash": "1000000", "commission_rate": 0.0, "slippage_bps": 0.0,
    });
    assert_eq!(lots_of(edited.clone()), 5);
    edited["minimum_purchasable_lots"] = json!(2);
    assert_eq!(lots_of(edited), 2);

    let today = env.ok(
        "POST",
        "/api/strategies/today",
        Some(json!({
            "strategy_id": named["strategy_id"], "version": named["version"],
            "parameters": {"p": 14}, "minimum_purchasable_lots": 3,
        })),
    );
    assert_eq!(today["settings"]["minimum_purchasable_lots"], 3);
    let paper = env.ok(
        "POST",
        "/api/tradings",
        Some(json!({
            "strategy_id": named["strategy_id"], "version": named["version"],
            "parameters": {"p": 14}, "from": sessions[20].to_string(), "initial_cash": "1000000",
            "commission_rate": 0.0, "slippage_bps": 0.0, "human_confirmed": true,
            "minimum_purchasable_lots": 3,
        })),
    );
    assert_eq!(paper["settings"]["minimum_purchasable_lots"], 3);

    // Not a whole number of at least 1.
    for bad in [json!(0), json!(1.5), json!("2")] {
        env.refused(
            "POST",
            "/api/strategies/preview",
            conditions(&named, Some(bad)),
            400,
            "INVALID_PREVIEW",
        );
    }
}

#[test]
fn a_run_names_its_budget_lots_and_follow_flag_and_none_is_read_from_the_settings() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let mut body = definition();
    body["name"] = json!("RSI");
    body["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(body));
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 2})),
    );
    let conditions = |extra: Value| {
        let mut body = json!({
            "strategy_id": saved["strategy_id"], "version": saved["version"],
            "parameters": {"p": 14}, "from": sessions[20].to_string(),
            "to": sessions[sessions.len() - 1].to_string(),
            "initial_cash": "1000000", "commission_rate": 0.0, "slippage_bps": 0.0,
            "target_gross_budget_jpy": 300_000, "minimum_purchasable_lots": 4,
            "budget_follows_cash": false,
        });
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        body
    };
    let exact = |path: &str, body: Value| {
        let mut stream = env.send_exact("POST", path, Some(body));
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, text) = response.split_once("\r\n\r\n").unwrap();
        let status: u16 = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, text.to_owned())
    };
    let settings_of = |extra: Value| {
        env.preview(conditions(extra)).last().unwrap()["request"]["settings"].clone()
    };
    // What the request names is what runs, whatever is saved.
    let named = settings_of(json!({}));
    assert_eq!(named["target_gross_budget_jpy"], 300_000);
    assert_eq!(named["minimum_purchasable_lots"], 4);
    // The budget follows the cash when the request says so, though the Settings say fixed.
    let follows = settings_of(json!({"budget_follows_cash": true}));
    assert_eq!(follows["target_gross_budget_jpy"].as_u64(), Some(u64::MAX));
    // And a fixed one wins over Settings that follow the cash.
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 2, "budget_follows_cash": true})),
    );
    assert_eq!(settings_of(json!({}))["target_gross_budget_jpy"], 300_000);

    // Leaving one out is refused, for every run, and the message says the Settings' values to
    // copy and which fields are missing; nothing is read from them.
    for path in [
        "/api/strategies/preview",
        "/api/strategies/today",
        "/api/tradings",
        "/api/operations",
        "/api/practices",
    ] {
        for key in [
            "target_gross_budget_jpy",
            "minimum_purchasable_lots",
            "budget_follows_cash",
        ] {
            let mut body = conditions(json!({
                "human_confirmed": true,
                "account": {"kind": "virtual", "initial_cash": "1000000"},
            }));
            body[key] = Value::Null;
            let (status, text) = exact(path, body);
            let value: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(
                (status, value["error"]["code"].as_str()),
                (400, Some("RUN_CONDITIONS_REQUIRED")),
                "{path} without {key}: {text}"
            );
            let message = value["error"]["message"].as_str().unwrap();
            assert!(message.contains(key), "{message}");
            assert!(message.contains("予算 1000000 円"), "{message}");
        }
    }
    // Several at once are all named.
    let (_, text) = exact(
        "/api/strategies/preview",
        conditions(json!({"target_gross_budget_jpy": null, "budget_follows_cash": null})),
    );
    assert!(
        text.contains("target_gross_budget_jpy・budget_follows_cash"),
        "{text}"
    );
    // Not a whole number of at least 1, or not a boolean.
    for bad in [json!(0), json!(1.5), json!("2")] {
        env.refused(
            "POST",
            "/api/strategies/preview",
            conditions(json!({"target_gross_budget_jpy": bad})),
            400,
            "INVALID_PREVIEW",
        );
    }
    env.refused(
        "POST",
        "/api/strategies/preview",
        conditions(json!({"budget_follows_cash": "yes"})),
        400,
        "INVALID_PREVIEW",
    );

    // A Paper (and so a practice or an operation, which share the setup) keeps what it named.
    let paper = env.ok(
        "POST",
        "/api/tradings",
        Some(conditions(json!({
            "from": sessions[20].to_string(), "initial_cash": "1000000",
            "human_confirmed": true, "target_gross_budget_jpy": 400_000,
            "minimum_purchasable_lots": 3, "budget_follows_cash": false,
        }))),
    );
    assert_eq!(paper["settings"]["target_gross_budget_jpy"], 400_000);
    assert_eq!(paper["settings"]["minimum_purchasable_lots"], 3);
    assert_eq!(paper["settings"]["budget_follows_cash"], false);
}

#[test]
fn strip_strategy_lots_records_the_value_then_takes_the_key_out_of_the_version() {
    let env = Env::start();
    let mut body = definition();
    body["name"] = json!("RSI");
    body["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(body));
    let folder = env
        .data_root()
        .join("strategies")
        .join(saved["strategy_id"].as_str().unwrap());
    // A version as it was saved before the minimum lots left the Strategy.
    let path = folder.join("1.json");
    let mut row: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    row["minimum_purchasable_lots"] = json!(4);
    fs::write(&path, row.to_string()).unwrap();

    let checked = env.qrp(&["strip-strategy-lots", "--check"]);
    assert!(
        checked.contains("1 versions carry minimum_purchasable_lots"),
        "{checked}"
    );
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains("minimum_purchasable_lots")
    );
    let record = env
        .data_root()
        .join("strategies")
        .join("removed_minimum_lots.ndjson");
    assert!(!record.exists());

    env.qrp(&["strip-strategy-lots"]);
    assert!(
        !fs::read_to_string(&path)
            .unwrap()
            .contains("minimum_purchasable_lots")
    );
    let recorded: Value =
        serde_json::from_str(fs::read_to_string(&record).unwrap().lines().next().unwrap()).unwrap();
    assert_eq!(
        recorded,
        json!({"strategy_id": saved["strategy_id"], "version": 1, "minimum_purchasable_lots": 4})
    );
    // Again: nothing carries it, and the record is not added to.
    let again = env.qrp(&["strip-strategy-lots"]);
    assert!(again.contains("0 versions carry"), "{again}");
    assert_eq!(fs::read_to_string(&record).unwrap().lines().count(), 1);
}

#[test]
fn strip_strategy_slots_records_the_values_then_takes_the_keys_out_of_the_version() {
    let env = Env::start();
    let mut body = definition();
    body["name"] = json!("RSI");
    body["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(body));
    let path = env
        .data_root()
        .join("strategies")
        .join(saved["strategy_id"].as_str().unwrap())
        .join("1.json");
    // A version as it was saved before the holding limit left the Strategy.
    let mut row: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    row["max_positions"] = json!(5);
    fs::write(&path, row.to_string()).unwrap();
    // It still reads (the old keys are ignored) and previews with the run's own limit.
    let listed = env.ok("GET", "/api/strategies", None);
    assert!(
        listed["strategies"][0]["versions"][0]
            .get("max_positions")
            .is_none()
    );

    let checked = env.qrp(&["strip-strategy-slots", "--check"]);
    assert!(
        checked.contains("1 versions carry max_positions"),
        "{checked}"
    );
    assert!(fs::read_to_string(&path).unwrap().contains("max_positions"));
    let record = env
        .data_root()
        .join("strategies")
        .join("removed_slots.ndjson");
    assert!(!record.exists());

    env.qrp(&["strip-strategy-slots"]);
    assert!(!fs::read_to_string(&path).unwrap().contains("max_positions"));
    let recorded: Value =
        serde_json::from_str(fs::read_to_string(&record).unwrap().lines().next().unwrap()).unwrap();
    assert_eq!(recorded["strategy_id"], saved["strategy_id"]);
    assert_eq!(recorded["version"], 1);
    assert_eq!(recorded["max_positions"], 5);
    // Again: nothing carries them, and the record is not added to.
    let again = env.qrp(&["strip-strategy-slots"]);
    assert!(again.contains("0 versions carry"), "{again}");
    assert_eq!(fs::read_to_string(&record).unwrap().lines().count(), 1);
}

#[test]
fn copy_slots_to_runs_gives_the_operation_the_limit_of_its_version_once() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let mut confirmed = operation_body(&env, &sessions);
    confirmed["human_confirmed"] = json!(true);
    let created = env.ok("POST", "/api/operations", Some(confirmed));
    let id = created["operation_id"].as_str().unwrap().to_owned();
    let strategy = created["strategy_id"].as_str().unwrap().to_owned();
    // The version as it was saved before the limit left the Strategy.
    let version = env
        .data_root()
        .join("strategies")
        .join(&strategy)
        .join("1.json");
    let mut row: Value = serde_json::from_str(&fs::read_to_string(&version).unwrap()).unwrap();
    row["max_positions"] = json!(5);
    fs::write(&version, row.to_string()).unwrap();
    let definition_file = env.data_root().join("operations").join(&id).join("1.json");
    let before = fs::read_to_string(&definition_file).unwrap();
    let record = env
        .data_root()
        .join("operations")
        .join("slots_copied.ndjson");

    let checked = env.qrp(&["copy-slots-to-runs", "--check"]);
    assert!(
        checked.contains(&format!("{id}: max_positions 5")),
        "{checked}"
    );
    assert_eq!(fs::read_to_string(&definition_file).unwrap(), before);
    assert!(!record.exists());

    let written = env.qrp(&["copy-slots-to-runs"]);
    assert!(
        written.contains(&format!("{id}: max_positions 5")),
        "{written}"
    );
    let after: Value =
        serde_json::from_str(&fs::read_to_string(&definition_file).unwrap()).unwrap();
    assert_eq!(after["settings"]["max_positions"], 5);
    assert_eq!(fs::read_to_string(&record).unwrap().lines().count(), 1);

    // Again: it already holds the limit, and nothing is added.
    let again = env.qrp(&["copy-slots-to-runs"]);
    assert!(!again.contains("max_positions 5"), "{again}");
    assert!(again.contains("1 already hold it"), "{again}");
    assert_eq!(fs::read_to_string(&record).unwrap().lines().count(), 1);
}

#[test]
fn a_practice_asks_day_by_day_and_buying_every_candidate_is_the_preview() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let mut save = definition();
    save["name"] = json!("RSI");
    save["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(save));
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let (from, to) = (sessions[20], sessions[40]);
    let create = json!({
        "strategy_id": saved["strategy_id"], "parameters": {"p": 14},
        "from": from.to_string(), "to": to.to_string(), "initial_cash": "1000000",
        "commission_rate": 0.0, "slippage_bps": 10.0, "blind": true,
    });
    env.refused(
        "POST",
        "/api/practices",
        create.clone(),
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
    );
    let mut confirmed = create.clone();
    confirmed["human_confirmed"] = json!(true);
    let created = env.ok("POST", "/api/practices", Some(confirmed.clone()));
    assert_eq!(created["practice_id"], "p1", "{created}");
    assert_eq!(created["name"], "RSI");
    assert_eq!(created["blind"], true);
    assert_eq!(created["repeat"], false);
    assert_eq!(created["records"], json!([]));
    // A second practice of the same Strategy and days is marked as a repeat.
    assert_eq!(
        env.ok("POST", "/api/practices", Some(confirmed))["repeat"],
        true
    );
    env.ok(
        "POST",
        "/api/practices/p2/delete",
        Some(json!({"human_confirmed": true})),
    );

    // The first question is the first day with candidates; nothing of a later day is in it.
    let first = &created["next"];
    assert_eq!(first["state"], "question", "{first}");
    let day = first["question"]["decision"].as_str().unwrap().to_owned();
    let day_k = sessions.iter().position(|d| d.to_string() == day).unwrap();
    assert!(day_k >= 20);
    let text = first.to_string();
    for later in &sessions[day_k + 1..] {
        assert!(!text.contains(&later.to_string()), "{later} in {text}");
    }
    assert_eq!(
        env.ok("GET", "/api/practices/p1/question", None)["question"],
        first["question"]
    );
    // What the screen draws beside it ends on that day: the days, each candidate's closes and
    // the market index.
    let question = &first["question"];
    let days = question["days"].as_array().unwrap();
    assert_eq!(days.last().unwrap(), &json!(day));
    assert_eq!(question["market"].as_array().unwrap().len(), days.len());
    for c in question["candidates"].as_array().unwrap() {
        assert_eq!(c["closes"].as_array().unwrap().len(), days.len());
        // The candles: open, high, low, close of each of those days (no split here, so the
        // adjusted close is the close), and nothing after the day.
        let (bars, closes) = (
            c["bars"].as_array().unwrap(),
            c["closes"].as_array().unwrap(),
        );
        assert_eq!(bars.len(), days.len());
        for (bar, close) in bars.iter().zip(closes) {
            match bar.as_array() {
                Some(bar) => {
                    assert_eq!(bar.len(), 4, "{bar:?}");
                    let (high, low) = (bar[1].as_f64().unwrap(), bar[2].as_f64().unwrap());
                    assert!(low <= bar[0].as_f64().unwrap() && bar[0].as_f64().unwrap() <= high);
                    assert!((bar[3].as_f64().unwrap() - close.as_f64().unwrap()).abs() < 1e-9);
                }
                None => assert!(close.is_null()),
            }
        }
        // The shape of the recent moves needs 61 closes; this world has 20 before the day.
        assert!(c.get("shape").is_some_and(Value::is_null), "{c}");
    }
    // The day before the practice's first day is not offered as a day to stop at.
    let previous = (day_k > 20).then(|| sessions[day_k - 1].to_string());
    assert_eq!(question["previous_day"], json!(previous));

    // Only the day asked about, and every candidate once.
    let all_buy = |question: &Value| -> Value {
        let choices: Vec<Value> = question["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| json!({"instrument_id": c["instrument_id"], "choice": "buy"}))
            .collect();
        json!({"day": question["decision"], "choices": choices, "human_confirmed": true})
    };
    let mut wrong_day = all_buy(&first["question"]);
    wrong_day["day"] = json!(sessions[day_k + 1].to_string());
    env.refused(
        "POST",
        "/api/practices/p1/decide",
        wrong_day,
        409,
        "PRACTICE_DAY_MISMATCH",
    );
    let mut missing = all_buy(&first["question"]);
    missing["choices"] = json!([]);
    env.refused(
        "POST",
        "/api/practices/p1/decide",
        missing,
        400,
        "PRACTICE_CHOICES_INVALID",
    );
    let mut unconfirmed = all_buy(&first["question"]);
    unconfirmed["human_confirmed"] = json!(false);
    env.refused(
        "POST",
        "/api/practices/p1/decide",
        unconfirmed,
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
    );

    // Buy every candidate on every day asked, to the end; undecided days block finishing.
    env.refused(
        "POST",
        "/api/practices/p1/finish",
        json!({"human_confirmed": true}),
        409,
        "PRACTICE_UNDECIDED_DAY",
    );
    let (status, value) = env.call("GET", "/api/practices/p1/result", None);
    assert_eq!(
        (status, value["error"]["code"].as_str()),
        (409, Some("PRACTICE_NOT_FINISHED"))
    );
    let mut state = first.clone();
    let mut asked = 0;
    while state["state"] == "question" {
        asked += 1;
        assert!(asked <= 25, "{state}");
        state = env.ok(
            "POST",
            "/api/practices/p1/decide",
            Some(all_buy(&state["question"])),
        );
    }
    assert_eq!(state["state"], "complete");
    let recorded = env.ok("GET", "/api/practices/p1", None);
    assert_eq!(recorded["records"].as_array().unwrap().len(), asked);
    assert_eq!(recorded["records"][0]["kind"], "decision");

    // The result is read only from the finished practice, and it is the plain Preview's.
    let finished = env.ok(
        "POST",
        "/api/practices/p1/finish",
        Some(json!({"human_confirmed": true})),
    );
    assert_eq!(finished["finished"]["end_day"], to.to_string());
    let events = env.preview(json!({
        "strategy_id": saved["strategy_id"], "version": saved["version"],
        "parameters": {"p": 14}, "from": from.to_string(), "to": to.to_string(),
        "initial_cash": "1000000", "commission_rate": 0.0, "slippage_bps": 10.0,
    }));
    let complete = events.last().unwrap();
    assert_eq!(
        finished["summary"]["result"]["final_equity"],
        complete["result"]["final_equity"]
    );
    assert_eq!(finished["summary"]["counts"], complete["counts"]);
    // The trades in total are those of the Preview of the same period.
    assert_eq!(finished["summary"]["trades"], complete["trades"]);
    assert!(finished["summary"]["trades"]["closed"].is_u64());
    // A finished practice's result can be read again (same as when it ended).
    let again = env.ok("GET", "/api/practices/p1/result", None);
    assert_eq!(again["summary"], finished["summary"]);
    assert_eq!(again["finished"], finished["finished"]);
    env.refused(
        "POST",
        "/api/practices/p1/finish",
        json!({"human_confirmed": true}),
        409,
        "PRACTICE_FINISHED",
    );
    let (status, value) = env.call("GET", "/api/practices/p1/question", None);
    assert_eq!(
        (status, value["error"]["code"].as_str()),
        (409, Some("PRACTICE_FINISHED"))
    );

    // Buying every candidate is the automatic world: nothing diverges, the two results and
    // curves are the same.
    let comparison = env.ok("GET", "/api/practices/p1/comparison", None);
    assert_eq!(comparison["divergences"], json!([]));
    assert_eq!(comparison["first_divergence"], Value::Null);
    assert_eq!(comparison["human"], comparison["auto"]);
    assert_eq!(comparison["human"]["trades"], complete["trades"]);
    assert_eq!(comparison["human_curve"], comparison["auto_curve"]);
    assert_eq!(comparison["end_day"], to.to_string());

    // Passing over every candidate of the first day diverges from it: the day is listed with
    // what was passed, and the run is no longer the automatic one.
    let made = env.ok(
        "POST",
        "/api/practices",
        Some({
            let mut again = create.clone();
            again["human_confirmed"] = json!(true);
            again
        }),
    );
    assert_eq!(made["practice_id"], "p3");
    let (status, value) = env.call("GET", "/api/practices/p3/comparison", None);
    assert_eq!(
        (status, value["error"]["code"].as_str()),
        (409, Some("PRACTICE_NOT_FINISHED"))
    );
    let mut state = made["next"].clone();
    let first_day = state["question"]["decision"].clone();
    let shown = state["question"]["candidates"].as_array().unwrap().len();
    let mut passing = true;
    while state["state"] == "question" {
        let mut body = all_buy(&state["question"]);
        if passing {
            for choice in body["choices"].as_array_mut().unwrap() {
                choice["choice"] = json!("pass");
                choice["reason"] = json!("見送り");
            }
            passing = false;
        }
        let was_passing = body["choices"][0]["choice"] == "pass";
        state = env.ok("POST", "/api/practices/p3/decide", Some(body));
        if was_passing && state["state"] == "question" {
            // The passed candidates are followed to the day asked about, and nothing after it.
            let decision = state["question"]["decision"].as_str().unwrap().to_owned();
            let text = state.to_string();
            for later in sessions.iter().filter(|d| d.to_string() > decision) {
                assert!(!text.contains(&later.to_string()), "{later} in {text}");
            }
            let shadow = &env.ok("GET", "/api/practices/p3/shadow", None);
            assert_eq!(shadow["day"], json!(decision));
            let text = shadow.to_string();
            for later in sessions.iter().filter(|d| d.to_string() > decision) {
                assert!(!text.contains(&later.to_string()), "{later} in {text}");
            }
            let held = shadow["holdings"].as_array().unwrap();
            assert_eq!(held.len(), shown.min(10), "{shadow}");
            assert_eq!(shadow["truncated"], json!(shown.saturating_sub(10)));
            for h in held {
                assert_eq!(h["passed_day"], first_day);
                assert!(h["buy_day"].as_str().unwrap() <= decision.as_str(), "{h}");
                if h["state"] == "closed" {
                    assert!(h["sell_day"].as_str().unwrap() <= decision.as_str(), "{h}");
                    assert!(h["return"].is_number());
                }
            }
        }
    }
    env.ok(
        "POST",
        "/api/practices/p3/finish",
        Some(json!({"human_confirmed": true})),
    );
    let comparison = env.ok("GET", "/api/practices/p3/comparison", None);
    assert_eq!(comparison["first_divergence"], first_day);
    let diverged = &comparison["divergences"][0];
    assert_eq!(diverged["kind"], "decision");
    assert_eq!(diverged["shown"], json!(shown));
    assert_eq!(diverged["bought"], 0);
    assert_eq!(diverged["passed"].as_array().unwrap().len(), shown);
    assert_eq!(diverged["passed"][0]["reason"], "見送り");
    assert_eq!(comparison["divergences"].as_array().unwrap().len(), 1);
    // The automatic side is still the plain Preview's result.
    assert_eq!(
        comparison["auto"]["result"],
        env.ok("GET", "/api/practices/p1/comparison", None)["auto"]["result"]
    );
    assert_ne!(comparison["human"], comparison["auto"]);

    // Every candidate shown is checked against what buying it would have become: the passed
    // ones are those of the first day, and the rest are the ones bought.
    let (status, value) = env.call("GET", "/api/practices/p3/answers", None);
    assert_eq!(status, 200, "{value}");
    let checked = value["answers"].as_array().unwrap();
    assert!(checked.len() >= shown, "{value}");
    let passed: Vec<&Value> = checked.iter().filter(|c| c["choice"] == "pass").collect();
    assert_eq!(passed.len(), shown);
    assert!(passed.iter().all(|c| c["day"] == first_day));
    assert_eq!(value["passed"]["candidates"], json!(shown));
    assert_eq!(
        value["bought"]["candidates"].as_u64().unwrap() + shown as u64,
        checked.len() as u64
    );
    for c in checked {
        let status = c["status"].as_str().unwrap();
        assert!(
            ["closed", "open", "held_before", "not_bought"].contains(&status),
            "{c}"
        );
        assert_eq!(c["return"].is_number(), status == "closed", "{c}");
    }
    let (status, value) = env.call("GET", "/api/practices/p2/answers", None);
    assert_eq!(status, 404, "{value}");
    // The runs of a comparison and of the answers are made outside the store's lock, in
    // areas of their own, and leave nothing behind.
    let left: Vec<String> = std::fs::read_dir(env.data_root().join("practices/p3"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("auto") || name.contains("check"))
        .collect();
    assert_eq!(left, Vec::<String>::new());

    // Deleting hides it; the files stay.
    let listed = env.ok("GET", "/api/practices", None);
    assert_eq!(listed["practices"].as_array().unwrap().len(), 2);
    env.ok(
        "POST",
        "/api/practices/p3/delete",
        Some(json!({"human_confirmed": true})),
    );
    env.ok(
        "POST",
        "/api/practices/p1/delete",
        Some(json!({"human_confirmed": true})),
    );
    assert_eq!(
        env.ok("GET", "/api/practices", None)["practices"],
        json!([])
    );
    assert!(
        env.data_root()
            .join("practices/p1/decisions.ndjson")
            .exists()
    );
    let (status, _) = env.call("GET", "/api/practices/p1", None);
    assert_eq!(status, 404);
}

#[test]
fn a_practice_goes_to_the_confirmation_when_the_slots_are_full() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    // One holding at a time: the first candidate bought fills the only slot.
    let mut save = definition();
    save["name"] = json!("上限1");
    save["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(save));
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let made = env.ok(
        "POST",
        "/api/practices",
        Some(json!({
            "strategy_id": saved["strategy_id"], "parameters": {"p": 14},
            "from": sessions[20].to_string(), "to": sessions[40].to_string(),
            "initial_cash": "1000000", "commission_rate": 0.0, "slippage_bps": 10.0,
            "max_positions": 1, "human_confirmed": true,
        })),
    );
    let question = made["next"]["question"].clone();
    let day = question["decision"].clone();
    let candidates = question["candidates"].as_array().unwrap();
    assert!(candidates.len() >= 2, "{question}");
    assert_eq!(question["free_slots"], json!(1));
    assert!(question["selling"].is_array(), "{question}");
    // The volume of each candidate stands beside its candles: a number (shares) or null for
    // each day, never a 0 made up.
    for c in candidates {
        let volumes = c["volumes"].as_array().unwrap();
        assert_eq!(volumes.len(), question["days"].as_array().unwrap().len());
        assert!(
            volumes
                .iter()
                .all(|v| v.is_null() || v.as_f64().is_some_and(|v| v > 0.0))
        );
        assert_eq!(volumes.last().unwrap(), &json!(1000.0));
    }
    let id = |k: usize| candidates[k]["instrument_id"].clone();
    let choice = |k: usize, pick: &str| json!({"instrument_id": id(k), "choice": pick});

    // What the first candidate bought would become, by the engine's own allocation: ordered
    // with its shares, and the one slot filled. Nothing is recorded by asking.
    let estimate = env.ok(
        "POST",
        "/api/practices/p1/estimate",
        Some(json!({"day": day, "choices": [choice(0, "buy")]})),
    );
    assert_eq!(estimate["day"], day);
    assert_eq!(estimate["free_slots"], json!(1));
    assert_eq!(
        (&estimate["ordered"], &estimate["filled"]),
        (&json!(1), &json!(true))
    );
    assert_eq!(estimate["buys"][0]["instrument_id"], id(0));
    assert_eq!(estimate["buys"][0]["ordered"], true);
    assert!(
        estimate["buys"][0]["quantity"].as_u64().unwrap() >= 100,
        "{estimate}"
    );
    assert_eq!(
        env.ok("GET", "/api/practices/p1", None)["records"],
        json!([])
    );
    // A pass fills nothing; a day other than the one asked about is refused.
    let passed = env.ok(
        "POST",
        "/api/practices/p1/estimate",
        Some(json!({"day": day, "choices": [choice(0, "pass")]})),
    );
    assert_eq!(
        (&passed["ordered"], &passed["filled"]),
        (&json!(0), &json!(false))
    );
    env.refused(
        "POST",
        "/api/practices/p1/estimate",
        json!({"day": sessions[41].to_string(), "choices": [choice(0, "buy")]}),
        409,
        "PRACTICE_DAY_MISMATCH",
    );
    env.refused(
        "POST",
        "/api/practices/p1/estimate",
        json!({"day": day, "choices": [{"instrument_id": "JP_9999", "choice": "buy"}]}),
        400,
        "PRACTICE_CHOICES_INVALID",
    );
    // The short form (the buys only: a request has a size limit and a day can have thousands of
    // candidates) asks the same.
    let short = env.ok(
        "POST",
        "/api/practices/p1/estimate",
        Some(json!({"day": day, "buys": [id(0)]})),
    );
    assert_eq!(short, estimate);
    env.refused(
        "POST",
        "/api/practices/p1/estimate",
        json!({"day": day}),
        400,
        "INVALID_PRACTICE",
    );

    // Passing the first and stopping there leaves the slot free: refused. Passing the first,
    // buying the second and stopping is allowed, and the rest is not asked.
    env.refused(
        "POST",
        "/api/practices/p1/decide",
        json!({"day": day, "choices": [choice(0, "pass")], "human_confirmed": true}),
        400,
        "PRACTICE_CHOICES_INVALID",
    );
    // The short form `{answered, buys, reasons}` (the first `answered` candidates, of which
    // `buys` are bought and the rest passed) says the same without listing the passes.
    env.refused(
        "POST",
        "/api/practices/p1/decide",
        json!({"day": day, "answered": 1, "buys": [], "human_confirmed": true}),
        400,
        "PRACTICE_CHOICES_INVALID",
    );
    env.refused(
        "POST",
        "/api/practices/p1/decide",
        json!({"day": day, "answered": 1, "buys": [id(1)], "human_confirmed": true}),
        400,
        "PRACTICE_CHOICES_INVALID",
    );
    env.refused(
        "POST",
        "/api/practices/p1/decide",
        json!({"day": day, "answered": 2, "buys": [id(1)],
            "reasons": {"JP_9999": "x"}, "human_confirmed": true}),
        400,
        "PRACTICE_CHOICES_INVALID",
    );
    let next = env.ok(
        "POST",
        "/api/practices/p1/decide",
        Some(json!({"day": day, "answered": 2, "buys": [id(1)],
            "reasons": {id(0).as_str().unwrap(): "高い"}, "human_confirmed": true})),
    );
    let unasked = candidates.len() - 2;
    let records = env.ok("GET", "/api/practices/p1", None)["records"].clone();
    assert_eq!(records[0]["choices"].as_array().unwrap().len(), 2);
    assert_eq!(records[0]["choices"][0]["choice"], "pass");
    assert_eq!(records[0]["choices"][0]["reason"], "高い");
    assert_eq!(records[0]["choices"][1]["choice"], "buy");
    assert_eq!(
        records[0]["shown"].as_array().unwrap().len(),
        candidates.len()
    );
    // The next question is a later day, or the end.
    assert_ne!(next["question"]["decision"], day);

    // Play on, always buying the first candidate and stopping there, then end.
    let mut state = next;
    let mut asked = 0;
    while state["state"] == "question" {
        asked += 1;
        assert!(asked <= 25, "{state}");
        let q = &state["question"];
        let first = &q["candidates"][0]["instrument_id"];
        state = env.ok(
            "POST",
            "/api/practices/p1/decide",
            Some(json!({"day": q["decision"],
                "answered": 1, "buys": [first], "human_confirmed": true})),
        );
    }
    let finished = env.ok(
        "POST",
        "/api/practices/p1/finish",
        Some(json!({"human_confirmed": true})),
    );
    // The candidates not asked about are counted as such, apart from the passed ones.
    let outcomes = &finished["summary"]["decisions"]["outcomes"];
    assert_eq!(outcomes["HUMAN_PASSED"], json!(1), "{outcomes}");
    assert!(
        outcomes["HUMAN_UNASKED"].as_u64().unwrap() >= unasked as u64,
        "{outcomes}"
    );
    let answers = env.ok("GET", "/api/practices/p1/answers", None);
    assert_eq!(answers["passed"]["candidates"], json!(1), "{answers}");
    assert!(
        answers["unshown"].as_u64().unwrap() >= unasked as u64,
        "{answers}"
    );
    // Only answered candidates are checked: each is a buy or a pass, none unasked.
    let rows = answers["answers"].as_array().unwrap();
    assert!(
        rows.iter()
            .all(|r| r["choice"] == "buy" || r["choice"] == "pass")
    );
    assert_eq!(
        rows.len() + answers["unshown"].as_u64().unwrap() as usize,
        env.ok("GET", "/api/practices/p1", None)["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["shown"].as_array().map_or(0, Vec::len))
            .sum::<usize>()
    );
}

const CHART_SCRIPT: &str = "\
import primary jquants.equity.daily as s
ema_fast = ema(s.adj_close, 5, start=first)
ema_slow = ema(s.adj_close, 10, start=first)
macd_line = ema_fast - ema_slow
macd_signal = ema(macd_line, 4, start=first)
macd_hist = macd_line - macd_signal

entry(s.close > 0)
exit(pct_change(s.close, 1) < -0.02)

chart(ema_fast, ema_slow)
chart(macd_line, macd_signal, bars = macd_hist, hline = 0, pane = true)
";

/// `chart(…)` statements (strategy.md §2.2): the analysis lists and checks them, the trace is
/// the one of the script without them, and `preview/charts` draws their values for one
/// instrument without evaluating the Strategy.
#[test]
fn chart_statements_are_analyzed_and_drawn_apart_from_the_trace() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let (from, to) = (
        sessions[20].to_string(),
        sessions[sessions.len() - 1].to_string(),
    );
    let analysis = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": CHART_SCRIPT})),
    );
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    let charts = analysis["charts"].as_array().unwrap();
    assert_eq!(charts.len(), 2);
    assert_eq!(charts[0]["pane"], false);
    assert_eq!(charts[0]["lines"][0]["name"], "ema_fast");
    assert!(charts[0]["lines"][0]["label"].is_null() && charts[0]["lines"][0]["color"].is_null());
    assert_eq!(charts[1]["pane"], true);
    assert_eq!(charts[1]["bars"]["name"], "macd_hist");
    assert_eq!(charts[1]["hline"], 0.0);
    // A condition is a chart too: a band by default, marks when asked for.
    for (chart, mark, band) in [
        ("chart(s.close > 1)", json!(null), json!(null)),
        (
            "chart(s.close > 1, mark = hollow)",
            json!("hollow"),
            json!(null),
        ),
        (
            "chart(s.close > 1, mark = filled, band = true, pane = true)",
            json!("filled"),
            json!(true),
        ),
        // Hindsight functions: a number's window extreme, or a condition (mark, band).
        (
            "chart(hindsight_min(s.adj_close, 5), hindsight_max(s.adj_close, 5))",
            json!(null),
            json!(null),
        ),
        (
            "chart(hindsight_is_min(s.adj_close, 5), mark = filled)",
            json!("filled"),
            json!(null),
        ),
    ] {
        let script = CHART_SCRIPT.replace("chart(ema_fast, ema_slow)", chart);
        let good = env.ok(
            "POST",
            "/api/strategies/analyze",
            Some(json!({"script": script})),
        );
        assert_eq!(good["diagnostics"], json!([]), "{chart}: {good}");
        assert_eq!(good["charts"][0]["mark"], mark, "{chart}");
        assert_eq!(good["charts"][0]["band"], band, "{chart}");
    }
    // The variables the statements use are used.
    assert!(
        analysis["variables"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["used"] == true),
        "{analysis}"
    );

    // An expression that does not check is a diagnostic where it is written: a price line that
    // is not a price, a condition that is not a number, an unknown field.
    for (chart, code) in [
        ("chart(s.volume)", "STRATEGY_CHART"),
        ("chart(s.close, s.close > 1, pane = true)", "STRATEGY_CHART"),
        (
            "chart(s.close > 1, bars = s.volume, pane = true)",
            "STRATEGY_CHART",
        ),
        (
            "chart(s.volume, mark = filled, pane = true)",
            "STRATEGY_CHART",
        ),
        ("chart(s.close > 1, band = false)", "STRATEGY_SCRIPT_CHART"),
        ("chart(s.close > 1, mark = round)", "STRATEGY_SCRIPT_CHART"),
        ("chart(s.nothing, pane = true)", "DSL_UNKNOWN_ASSET_FIELD"),
        // Hindsight: k a whole number of days, the outermost of the expression, over a number.
        (
            "chart(hindsight_min(s.adj_close, 0))",
            "STRATEGY_SCRIPT_CHART",
        ),
        (
            "chart(hindsight_min(s.adj_close, 2.5))",
            "STRATEGY_SCRIPT_CHART",
        ),
        ("chart(hindsight_min(s.adj_close))", "STRATEGY_SCRIPT_CHART"),
        (
            "chart(hindsight_min(s.adj_close, 5) + 1)",
            "STRATEGY_SCRIPT_CHART",
        ),
        (
            "chart(hindsight_max(hindsight_min(s.adj_close, 2), 5))",
            "STRATEGY_SCRIPT_CHART",
        ),
        ("chart(hindsight_is_max(s.close > 1, 5))", "STRATEGY_CHART"),
        (
            "chart(hindsight_is_max(s.adj_close, 5), mark = round)",
            "STRATEGY_SCRIPT_CHART",
        ),
    ] {
        let script = CHART_SCRIPT.replace("chart(ema_fast, ema_slow)", chart);
        let bad = env.ok(
            "POST",
            "/api/strategies/analyze",
            Some(json!({"script": script})),
        );
        let found = bad["diagnostics"].as_array().unwrap();
        assert_eq!(found.len(), 1, "{chart}: {bad}");
        assert_eq!(found[0]["code"], code, "{chart}");
        let at = script.find(chart).unwrap();
        let start = found[0]["span"]["start"].as_u64().unwrap() as usize;
        assert!(
            script[..at].chars().count() <= start
                && start <= script[..at + chart.len()].chars().count(),
            "{chart}: {found:?}"
        );
    }

    // The trace is the one of the script without the statements, and has no chart or MACD.
    let plain_script: String = CHART_SCRIPT
        .lines()
        .filter(|line| !line.starts_with("chart("))
        .collect::<Vec<_>>()
        .join("\n");
    let instrument = format!("JP_{}", &CODES[0][..4]);
    let body = |script: &str| {
        json!({
            "definition": {"script": script}, "parameters": {},
            "from": from, "to": to, "instrument_id": instrument,
            "commission_rate": 0, "slippage_bps": 0,
        })
    };
    let with = env.ok(
        "POST",
        "/api/strategies/preview/trace",
        Some(body(CHART_SCRIPT)),
    );
    let without = env.ok(
        "POST",
        "/api/strategies/preview/trace",
        Some(body(&plain_script)),
    );
    assert_eq!(with, without);
    assert!(with.get("macd").is_none() && with.get("charts").is_none());
    // The built-in MACD is gone: no switch on the trace, no route.
    let mut asked = body(CHART_SCRIPT);
    asked["macd"] = json!(true);
    env.refused(
        "POST",
        "/api/strategies/preview/trace",
        asked,
        400,
        "INVALID_TRACE",
    );
    let (status, _) = env.call(
        "POST",
        "/api/strategies/preview/macd",
        Some(json!({"instrument_id": instrument, "from": from, "to": to})),
    );
    assert_eq!(status, 404);

    // The values of the statements, for the days of the trace.
    let drawn = env.ok(
        "POST",
        "/api/strategies/preview/charts",
        Some(json!({
            "definition": {"script": CHART_SCRIPT}, "instrument_id": instrument,
            "from": from, "to": to,
        })),
    );
    assert_eq!(drawn["days"], with["days"]["date"]);
    let shown = drawn["charts"].as_array().unwrap();
    assert_eq!(shown.len(), 2);
    assert_eq!(shown[0]["lines"].as_array().unwrap().len(), 2);
    assert_eq!(shown[1]["bars"]["name"], "macd_hist");
    assert_eq!(shown[1]["span"]["start"], charts[1]["span"]["start"]);
    let known = |series: &Value| {
        series["values"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v.is_number())
            .count()
    };
    assert!(known(&shown[0]["lines"][0]) > 0 && known(&shown[1]["bars"]) > 0);
    // `@label` and `@color` of a variable come with its line, in the analysis and in the values.
    let styled_script = CHART_SCRIPT.replace(
        "ema_fast = ",
        "@label \"短期\"\n@color \"#6b4c9a\"\nema_fast = ",
    );
    let styled = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": styled_script})),
    );
    assert_eq!(styled["diagnostics"], json!([]), "{styled}");
    assert_eq!(styled["charts"][0]["lines"][0]["label"], "短期");
    assert_eq!(styled["charts"][0]["lines"][0]["color"], "#6b4c9a");
    assert!(styled["charts"][0]["lines"][1]["color"].is_null());
    let styled_drawn = env.ok(
        "POST",
        "/api/strategies/preview/charts",
        Some(json!({
            "definition": {"script": styled_script}, "instrument_id": instrument,
            "from": from, "to": to,
        })),
    );
    assert_eq!(styled_drawn["charts"][0]["lines"][0]["label"], "短期");
    assert_eq!(styled_drawn["charts"][0]["lines"][0]["color"], "#6b4c9a");
    assert!(styled_drawn["charts"][0]["lines"][1]["label"].is_null());
    assert_eq!(
        styled_drawn["charts"][0]["lines"][0]["values"],
        shown[0]["lines"][0]["values"]
    );
    // A script without a statement draws nothing; a bad expression and a bad ask are refused.
    let none = env.ok(
        "POST",
        "/api/strategies/preview/charts",
        Some(json!({
            "definition": {"script": plain_script}, "instrument_id": instrument,
            "from": from, "to": to,
        })),
    );
    assert_eq!(none["charts"], json!([]));
    env.refused(
        "POST",
        "/api/strategies/preview/charts",
        json!({
            "definition": {"script": CHART_SCRIPT.replace("chart(ema_fast, ema_slow)", "chart(s.volume)")},
            "instrument_id": instrument, "from": from, "to": to,
        }),
        400,
        "STRATEGY_CHART",
    );
    env.refused(
        "POST",
        "/api/strategies/preview/charts",
        json!({"definition": {"script": CHART_SCRIPT}, "from": from, "to": to}),
        400,
        "INVALID_CHARTS",
    );
}

/// Hindsight functions (strategy.md §2.2): the window's lowest and highest and whether the day
/// is one, drawn from the days after it too; no role, variable use or other expression takes them.
#[test]
fn hindsight_functions_draw_the_window_and_are_refused_where_trading_reads() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let instrument = format!("JP_{}", &CODES[0][..4]);
    let script = |chart: &str| {
        format!(
            "import primary jquants.equity.daily as s\nentry(s.close > 0)\nexit(pct_change(s.close, 1) < -0.02)\n{chart}\n"
        )
    };
    let draw = |chart: &str, from: usize, to: usize| {
        env.ok(
            "POST",
            "/api/strategies/preview/charts",
            Some(json!({
                "definition": {"script": script(chart)}, "instrument_id": instrument,
                "from": sessions[from].to_string(), "to": sessions[to].to_string(),
            })),
        )
    };
    let last = sessions.len() - 1;
    let numbers = |drawn: &Value, chart: usize, line: usize| -> Vec<Option<f64>> {
        drawn["charts"][chart]["lines"][line]["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(Value::as_f64)
            .collect()
    };
    let plain = numbers(&draw("chart(s.adj_close)", 0, last), 0, 0);
    let k = 3;
    let drawn = draw(
        "chart(hindsight_min(s.adj_close, 3), hindsight_max(s.adj_close, 3))\nchart(hindsight_is_min(s.adj_close, 3), mark = filled)",
        20,
        last,
    );
    let (low, high) = (numbers(&drawn, 0, 0), numbers(&drawn, 0, 1));
    let is_low: Vec<Option<bool>> = drawn["charts"][1]["lines"][0]["values"]
        .as_array()
        .unwrap()
        .iter()
        .map(Value::as_bool)
        .collect();
    assert_eq!(drawn["charts"][1]["lines"][0]["kind"], "condition");
    assert_eq!(drawn["charts"][1]["lines"][0]["mark"], "filled");
    assert_eq!(low.len(), last - 20 + 1);
    let mut checked = 0;
    for (i, ((l, h), z)) in low.iter().zip(&high).zip(&is_low).enumerate() {
        let t = i + 20;
        if t + k > last {
            // The data's last k days have no future to read: unknown, not filled.
            assert!(l.is_none() && h.is_none() && z.is_none(), "day {t}");
            continue;
        }
        let window: Vec<f64> = plain[t - k..=t + k].iter().map(|v| v.unwrap()).collect();
        let (lo, hi) = (
            window.iter().copied().fold(f64::INFINITY, f64::min),
            window.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        );
        assert!(
            (l.unwrap() - lo).abs() < 1e-9 && (h.unwrap() - hi).abs() < 1e-9,
            "day {t}"
        );
        assert_eq!(*z, Some(plain[t].unwrap() <= lo), "day {t}");
        checked += 1;
    }
    assert!(checked > 5);
    // A day's value does not depend on where the period ends: the days after it are read.
    let shorter = draw("chart(hindsight_min(s.adj_close, 3))", 20, last - 2 * k);
    let shorter = numbers(&shorter, 0, 0);
    assert_eq!(shorter.len(), last - 2 * k - 20 + 1);
    assert!(shorter.iter().all(Option::is_some), "{shorter:?}");
    assert_eq!(shorter[..], low[..shorter.len()]);

    // The analysis says which function and k.
    let analysis = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": script("chart(hindsight_max(s.adj_close, 7))")})),
    );
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert_eq!(
        analysis["charts"][0]["lines"][0]["hindsight"],
        json!({"function": "hindsight_max", "k": 7})
    );
    assert_eq!(analysis["charts"][0]["lines"][0]["expanded"], "s.adj_close");

    // A variable only a chart uses may hold one; a role that reads it, or one written in a
    // role, is refused as hindsight.
    let in_chart = "low = hindsight_min(s.adj_close, 4)\nchart(low)";
    let good = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": script(in_chart)})),
    );
    assert_eq!(good["diagnostics"], json!([]), "{good}");
    for bad_script in [
        script("chart(low)").replace(
            "entry(s.close > 0)",
            "low = hindsight_min(s.adj_close, 4)\nentry(low > 0)",
        ),
        script("chart(s.close)")
            .replace("entry(s.close > 0)", "entry(hindsight_min(s.close, 3) > 0)"),
        script("chart(s.close)").replace(
            "exit(pct_change(s.close, 1) < -0.02)",
            "exit(hindsight_is_max(s.close, 3))",
        ),
    ] {
        let bad = env.ok(
            "POST",
            "/api/strategies/analyze",
            Some(json!({"script": bad_script})),
        );
        let codes: Vec<&str> = bad["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["code"].as_str().unwrap())
            .collect();
        assert_eq!(
            codes.first(),
            Some(&"DSL_HINDSIGHT_NOT_ALLOWED"),
            "{bad_script}: {bad}"
        );
    }
}

/// `data-check` tells what a Strategy reads of the data beside what the Lake holds and what the
/// J-Quants plans reach; it refuses nothing, and a bad ask is a 400.
#[test]
fn data_check_lists_the_sources_a_strategy_reads_beside_the_lake_and_the_plans() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let script = "import primary jquants.equity.daily as s\nuniverse(market_in(111), price_max(5000))\nentry(s.close > 0 & s.market_cap > 1 & s.earnings_in > 7)\nexit(s.f_op < 0)\n";
    let body = |from: Option<String>, to: Option<String>| json!({"definition": {"script": script}, "from": from, "to": to});
    let answer = env.ok("POST", "/api/strategies/data-check", Some(body(None, None)));
    // The period defaults to the days of the daily bars.
    assert_eq!(answer["period"]["from"], json!(sessions[0].to_string()));
    assert_eq!(
        answer["period"]["to"],
        json!(sessions[sessions.len() - 1].to_string())
    );
    // The system works as of the Lake's last day; how far that is from the clock is a fact.
    assert_eq!(
        answer["data_last_day"],
        json!(sessions[sessions.len() - 1].to_string())
    );
    assert!(answer["days_before_today"].is_i64());
    let needs = answer["needs"].as_array().unwrap();
    let sources: Vec<&str> = needs
        .iter()
        .map(|n| n["source"].as_str().unwrap())
        .collect();
    assert_eq!(
        sources,
        [
            "equities/bars/daily",
            "equities/master",
            "equities/valuation",
            "fins/earnings-date",
            "fins/summary",
            "markets/calendar"
        ],
        "{answer}"
    );
    let of = |source: &str| needs.iter().find(|n| n["source"] == source).unwrap();
    assert_eq!(
        of("equities/bars/daily")["lake"]["from"],
        json!(sessions[0].to_string())
    );
    assert_eq!(of("equities/bars/daily")["gaps"], json!([]));
    assert_eq!(
        of("equities/bars/daily")["reads"],
        json!(["close", "universe: price"])
    );
    assert_eq!(of("equities/master")["reads"], json!(["universe: markets"]));
    assert_eq!(of("fins/summary")["reads"], json!(["f_op"]));
    assert_eq!(of("fins/earnings-date")["reads"], json!(["earnings_in"]));
    // Four plans per J-Quants source, each saying whether it provides and reaches the period.
    let plans = of("fins/summary")["plans"].as_array().unwrap();
    assert_eq!(plans.len(), 4);
    assert!(
        plans
            .iter()
            .all(|p| p["provided"] == true && p["reaches"]["from"].is_string())
    );
    // An asked period beyond the Lake's days is a gap, told with its days.
    let before = sessions[0].to_string();
    let asked = env.ok(
        "POST",
        "/api/strategies/data-check",
        Some(body(
            Some("2000-01-04".into()),
            Some(sessions[5].to_string()),
        )),
    );
    let gap = &asked["needs"][0]["gaps"][0];
    assert_eq!(gap["kind"], json!("before_first_row"), "{asked}");
    assert_eq!(gap["from"], json!("2000-01-04"));
    assert!(gap["to"].as_str().unwrap() < before.as_str());
    // Nothing is refused for what it reads; a bad day is.
    env.refused(
        "POST",
        "/api/strategies/data-check",
        json!({"definition": {"script": script}, "from": "x"}),
        400,
        "INVALID_DATA_CHECK",
    );
    env.refused(
        "POST",
        "/api/strategies/data-check",
        json!({"definition": {"script": script}, "from": "2024-02-01", "to": "2024-01-01"}),
        400,
        "INVALID_DATA_CHECK",
    );
}

/// Saves the test Strategy and the Settings, and answers the body of an operation created
/// from the 21st session (the account's cash 1,000,000 yen).
fn operation_body(env: &Env, sessions: &[Date]) -> Value {
    let mut save = definition();
    save["name"] = json!("RSI");
    save["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(save));
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    json!({
        "strategy_id": saved["strategy_id"], "version": saved["version"],
        "parameters": {"p": 14}, "from": sessions[20].to_string(),
        "account": {"kind": "virtual", "initial_cash": "1000000"},
        "commission_rate": 0.0, "slippage_bps": 10.0,
        "target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1,
        "budget_follows_cash": false,
        // Kept on its version, so that the tests of the settings count what they change.
        "follow": false,
    })
}

#[test]
fn an_operation_follows_the_strategy_by_default_and_the_setting_changes_it() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let last = sessions[sessions.len() - 1];
    let mut create = operation_body(&env, &sessions);
    // The default: no `follow`, and the version left out is the Strategy's latest.
    let object = create.as_object_mut().unwrap();
    object.remove("follow");
    object.remove("version");
    create["human_confirmed"] = json!(true);
    let created = env.ok("POST", "/api/operations", Some(create));
    assert_eq!(created["follow"], true, "{created}");
    assert_eq!(created["version"], 1);
    assert_eq!(created["settings_version"], 2);
    let history = created["settings_history"].as_array().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["changes"]["follow"], json!([false, true]));
    assert_eq!(history[0]["source"], "created");
    assert_eq!(history[0]["effective_from"], created["from"]);

    // Turning it off applies from the day after the last recorded day.
    let confirm = json!({"human_confirmed": true});
    let mut off = confirm.clone();
    off["follow"] = json!(false);
    let off = env.ok("POST", "/api/operations/o1/settings", Some(off));
    assert_eq!(off["follow"], false);
    assert_eq!(off["settings_version"], 3);
    let change = &off["settings_history"][1];
    assert_eq!(change["changes"]["follow"], json!([true, false]));
    assert_eq!(change["source"], "manual");
    assert_eq!(change["effective_from"], last.next().to_string());
    // The same value again changes nothing.
    let mut again = confirm.clone();
    again["follow"] = json!(false);
    assert_eq!(
        env.ok("POST", "/api/operations/o1/settings", Some(again))["settings_version"],
        3
    );
    // On from a later day; a recorded day is refused, and so is a word that is not a day.
    let mut back = confirm.clone();
    back["follow"] = json!(true);
    back["effective_from"] = json!(sessions[2].to_string());
    env.refused(
        "POST",
        "/api/operations/o1/settings",
        back.clone(),
        400,
        "OPERATION_SETTING_INVALID",
    );
    back["effective_from"] = json!("x");
    env.refused(
        "POST",
        "/api/operations/o1/settings",
        back.clone(),
        400,
        "INVALID_OPERATION",
    );
    let later = last.next().next().next().to_string();
    back["effective_from"] = json!(later);
    let on = env.ok("POST", "/api/operations/o1/settings", Some(back));
    assert_eq!(on["follow"], true);
    assert_eq!(on["settings_history"][2]["effective_from"], later);
    back_to_bool(&env);

    // Nothing newer was saved: the check says so, and a switch is refused.
    let check = env.ok("POST", "/api/operations/o1/switch/check", Some(json!({})));
    assert_eq!(check["newer"], false, "{check}");
    assert_eq!(check["runnable"], Value::Null);
    env.refused(
        "POST",
        "/api/operations/o1/switch",
        confirm.clone(),
        409,
        "OPERATION_SWITCH_REFUSED",
    );
    // A newer content that renames `$p` to `$q`: the value of `$p` would stop having any
    // effect and `$q` would take its default, so the check asks for an approval and tells
    // what becomes of each value. It writes nothing.
    let mut renamed = definition();
    renamed["strategy_id"] = created["strategy_id"].clone();
    renamed["name"] = json!("RSI");
    renamed["human_confirmed"] = json!(true);
    renamed["declarations"] = json!(DECLARATIONS.replace("$p:14", "$q:9"));
    renamed["entry"] = json!(ENTRY.replace("$p", "$q"));
    assert_eq!(
        env.ok("POST", "/api/strategies", Some(renamed))["version"],
        2
    );
    let check = env.ok("POST", "/api/operations/o1/switch/check", Some(json!({})));
    assert_eq!(
        (&check["version"], &check["latest_version"], &check["newer"]),
        (&json!(1), &json!(2), &json!(true)),
        "{check}"
    );
    assert_eq!(check["runnable"], true);
    assert_eq!(check["needs_approval"], true);
    assert_eq!(check["carried"], json!([]));
    assert_eq!(check["dropped"], json!([{"name": "p", "value": 14}]));
    assert_eq!(check["filled"], json!([{"name": "q", "value": 9}]));
    let before = env.ok("GET", "/api/operations/o1", None);
    assert_eq!(before["version"], 1);
    assert_eq!(before["versions"].as_array().unwrap().len(), 1);
    // A value for a name the new content does not declare is refused; the switch needs the
    // confirmation; with a value for `$q` it is made from the next judgment day.
    env.refused(
        "POST",
        "/api/operations/o1/switch",
        json!({"parameters": {"p": 10}, "human_confirmed": true}),
        400,
        "OPERATION_PARAMETER_REJECTED",
    );
    env.refused(
        "POST",
        "/api/operations/o1/switch",
        json!({"parameters": {"q": 14}}),
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
    );
    let switched = env.ok(
        "POST",
        "/api/operations/o1/switch",
        Some(json!({"parameters": {"q": 14}, "human_confirmed": true})),
    );
    assert_eq!(switched["version"], 2, "{switched}");
    assert_eq!(switched["wanted_version"], Value::Null);
    let rows = switched["versions"].as_array().unwrap();
    let row = rows.last().unwrap();
    assert_eq!(
        (&row["from"], &row["version"], &row["source"]),
        (&json!(last.next().to_string()), &json!(2), &json!("manual"))
    );
    assert_eq!(switched["parameters"]["q"], 14);
    // The value of `$p` stays in the record (the days before the switch ran with it).
    assert_eq!(switched["parameters"]["p"], 14);
    let change = switched["settings_history"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(change["changes"]["parameters"], json!({"q": [null, 14]}));
    assert_eq!(change["effective_from"], last.next().to_string());
    // The journal is as it was: no recorded day changed.
    assert_eq!(switched["journal"], before["journal"]);
}

/// A `follow` that is not a boolean is refused at creation and in the settings.
fn back_to_bool(env: &Env) {
    env.refused(
        "POST",
        "/api/operations/o1/settings",
        json!({"follow": "yes", "human_confirmed": true}),
        400,
        "INVALID_OPERATION",
    );
}

#[test]
fn an_operation_runs_on_a_virtual_account_and_matches_the_paper_of_the_same_definition() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let last = sessions[sessions.len() - 1];
    let body = operation_body(&env, &sessions);
    let mut confirmed = body.clone();
    confirmed["human_confirmed"] = json!(true);
    env.refused(
        "POST",
        "/api/operations",
        body.clone(),
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
    );

    // Only the virtual account exists; the budget is the account's whole cash.
    let mut real = confirmed.clone();
    real["account"] = json!({"kind": "real", "account_id": "a1"});
    env.refused(
        "POST",
        "/api/operations",
        real,
        409,
        "REAL_ACCOUNT_NOT_READY",
    );
    for (field, value) in [
        ("budget_jpy", json!("500000")),
        ("reinvest", json!(false)),
        ("batch_enabled", json!(false)),
    ] {
        let mut other = confirmed.clone();
        other[field] = value;
        env.refused(
            "POST",
            "/api/operations",
            other,
            400,
            "OPERATION_SETTING_NOT_SUPPORTED",
        );
    }
    assert_eq!(
        env.ok("GET", "/api/operations", None)["operations"],
        json!([])
    );

    confirmed["name"] = json!("検証用");
    let created = env.ok("POST", "/api/operations", Some(confirmed));
    assert_eq!(created["operation_id"], "o1", "{created}");
    assert_eq!(created["name"], "検証用");
    assert_eq!(created["strategy_name"], "RSI");
    assert_eq!(created["account"]["kind"], "virtual");
    assert_eq!(created["account"]["initial_cash"], "1000000");
    assert_eq!(created["batch_enabled"], true);
    assert_eq!(created["can_resume"], false);
    assert_eq!(created["budget_jpy"], "1000000");
    assert_eq!(created["reinvest"], true);
    assert_eq!(created["priority"], 1);
    assert_eq!(created["settings_version"], 1);
    assert_eq!(created["state"], "RUNNING");
    assert_eq!(created["notice"], Value::Null);
    assert_eq!(created["settings_history"], json!([]));
    // The version in force, and the versions by day (one row, the version it was made with).
    assert_eq!(created["version"], created["versions"][0]["version"]);
    assert_eq!(created["wanted_version"], Value::Null);
    let versions = created["versions"].as_array().unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0]["from"], created["from"]);
    assert_eq!(versions[0]["source"], "created");

    // Advanced at creation: one journal line for the last day, in yen strings for the book.
    let journal = created["journal"].as_array().unwrap();
    assert_eq!(journal.len(), 1);
    assert_eq!(journal[0]["day"], last.to_string());
    assert_eq!(created["last"]["day"], last.to_string());
    assert_eq!(created["book"]["day"], last.to_string());
    let cash: f64 = created["book"]["cash"].as_str().unwrap().parse().unwrap();
    let holdings: f64 = created["book"]["holdings_value"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let equity: f64 = created["book"]["equity"].as_str().unwrap().parse().unwrap();
    assert!((cash + holdings - equity).abs() < 1e-6);
    // A virtual account's buying power is its own ledger cash.
    let effective = &created["effective"];
    assert_eq!(effective["account_available_source"]["method"], "ledger");
    assert_eq!(effective["usable"], created["book"]["cash"]);
    assert_eq!(effective["effective"], created["book"]["cash"]);
    assert_eq!(effective["earlier_in_order"], "0");

    // The same definition as a Paper records the same journal line, bit for bit.
    let mut paper = created.clone();
    paper = json!({
        "strategy_id": paper["strategy_id"], "version": paper["version"],
        "parameters": {"p": 14}, "from": sessions[20].to_string(), "initial_cash": "1000000",
        "commission_rate": 0.0, "slippage_bps": 10.0, "human_confirmed": true,
    });
    let trading = env.ok("POST", "/api/tradings", Some(paper));
    assert_eq!(trading["journal"][0]["equity"], journal[0]["equity"]);
    assert_eq!(trading["journal"][0]["cash"], journal[0]["cash"]);
    assert_eq!(trading["journal"][0]["holdings"], journal[0]["holdings"]);
    assert_eq!(
        trading["latest"]["result"]["final_equity"],
        created["latest"]["result"]["final_equity"]
    );

    // The detail tables are read with the operation's id.
    let trades = env.ok(
        "POST",
        "/api/strategies/preview/details",
        Some(json!({"operation_id": "o1", "kind": "trades"})),
    );
    assert_eq!(trades["total"], created["latest"]["counts"]["fills"]);
    env.refused(
        "POST",
        "/api/strategies/preview/details",
        json!({"operation_id": "o9", "kind": "trades"}),
        404,
        "OPERATION_NOT_FOUND",
    );

    let listed = env.ok("GET", "/api/operations", None);
    assert_eq!(listed["operations"][0]["last"]["day"], last.to_string());
    assert_eq!(listed["operations"][0]["effective"], created["effective"]);
    let (status, _) = env.call("GET", "/api/operations/o2", None);
    assert_eq!(status, 404);

    // The live report reads the same record: the orders of the last day by side, the
    // holdings, the session they go to, and no account (the operation's is virtual).
    let report = env.ok("GET", "/api/live-report", None);
    assert_eq!(report["frame"]["data_last_day"], last.to_string());
    assert_eq!(report["accounts"], json!([]));
    let row = &report["operations"][0];
    assert_eq!(row["operation_id"], "o1");
    assert_eq!(row["decision_day"], last.to_string());
    assert_eq!(row["current"], true);
    assert_eq!(row["execution"]["kind"], "OPEN_MARKET");
    assert_eq!(row["execution"]["session"]["estimated"], true);
    assert!(row["execution"]["session"]["day"].as_str().unwrap() > last.to_string().as_str());
    assert_eq!(row["book"], Value::Null);
    let entry = created["journal"].as_array().unwrap().last().unwrap();
    let sides = |direction: &str| {
        entry["next_orders"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|o| o["direction"] == direction)
            .map(|o| o["order_id"].clone())
            .collect::<Vec<_>>()
    };
    let ids = |key: &str| {
        row[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["order_id"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids("buys"), sides("BUY"));
    assert_eq!(ids("sells"), sides("SELL"));
    assert_eq!(
        row["holdings"].as_array().unwrap().len(),
        entry["holdings"].as_array().unwrap().len()
    );
    // The data ends before today (the fixture's days are past), which is told as a fact.
    let kinds: Vec<&str> = report["notices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"DATA_BEHIND"), "{report}");
    assert!(!kinds.contains(&"OPERATION_NOT_CURRENT"), "{report}");
}

#[test]
fn an_operation_names_its_own_tax_and_without_it_takes_the_settings() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let mut body = operation_body(&env, &sessions);
    body["human_confirmed"] = json!(true);
    body["max_positions"] = Value::Null;
    body["position_budget"] = Value::Null;
    let tax = |created: &Value| {
        let id = created["operation_id"].as_str().unwrap();
        let path = env.data_root().join("operations").join(id).join("1.json");
        let saved: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        saved["settings"]["withholding_tax"].clone()
    };
    // The Settings withhold (the default of a new data root).
    let created = env.ok("POST", "/api/operations", Some(body.clone()));
    assert_eq!(tax(&created), json!(true));
    let mut none = body.clone();
    none["withholding_tax"] = json!(false);
    let created = env.ok("POST", "/api/operations", Some(none));
    assert_eq!(tax(&created), json!(false));
    let mut bad = body.clone();
    bad["withholding_tax"] = json!("no");
    let mut stream = env.send_exact("POST", "/api/operations", Some(bad));
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(
        response.starts_with("HTTP/1.1 400") && response.contains("INVALID_OPERATION"),
        "{response}"
    );
}

#[test]
fn an_operation_keeps_the_most_one_instrument_may_cost_and_runs_as_the_preview_does() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let last = sessions[sessions.len() - 1];
    let mut body = operation_body(&env, &sessions);
    body["human_confirmed"] = json!(true);
    body["max_positions"] = Value::Null;
    // The request names it (a number or null): a body without the key is refused.
    let exact = |body: &Value| {
        let mut stream = env.send_exact("POST", "/api/operations", Some(body.clone()));
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, text) = response.split_once("\r\n\r\n").unwrap();
        let status: u16 = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, text.to_owned())
    };
    let (status, text) = exact(&body);
    assert_eq!(status, 400, "{text}");
    assert!(
        text.contains("RUN_CONDITIONS_REQUIRED") && text.contains("position_budget"),
        "{text}"
    );
    for bad in [json!(0), json!(2.5), json!("100000")] {
        let mut other = body.clone();
        other["position_budget"] = bad;
        let (status, text) = exact(&other);
        assert_eq!(status, 400, "{text}");
    }
    // Not with the run's own holding rule, as a Preview refuses it.
    let mut both = body.clone();
    both["position_budget"] = json!(200_000);
    both["add_buy"] = json!("forbid");
    let (status, text) = exact(&both);
    assert_eq!(status, 400, "{text}");
    assert!(
        text.contains("RUN_POSITION_BUDGET_WITH_HOLDING_RULE"),
        "{text}"
    );
    assert_eq!(
        env.ok("GET", "/api/operations", None)["operations"],
        json!([])
    );

    // Without one the record has no such field (the form of the operations made before).
    let mut none = body.clone();
    none["position_budget"] = Value::Null;
    let plain = env.ok("POST", "/api/operations", Some(none));
    assert!(
        plain["settings"].get("position_budget").is_none(),
        "{plain}"
    );
    let record = |id: &str| {
        fs::read_to_string(env.data_root().join("operations").join(id).join("1.json")).unwrap()
    };
    assert!(!record("o1").contains("position_budget"));

    // With one: kept in the record, and the run is the Preview's of the same conditions.
    let mut limited = body.clone();
    limited["position_budget"] = json!(200_000);
    let created = env.ok("POST", "/api/operations", Some(limited));
    assert_eq!(created["settings"]["position_budget"], 200_000, "{created}");
    assert!(record("o2").contains("position_budget"));
    let preview = |budget: Option<u64>| {
        let mut run = json!({
            "strategy_id": body["strategy_id"], "version": body["version"],
            "parameters": {"p": 14}, "from": sessions[20].to_string(), "to": last.to_string(),
            "initial_cash": "1000000", "commission_rate": 0.0, "slippage_bps": 10.0,
            "target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1,
            "budget_follows_cash": false, "max_positions": null,
        });
        if let Some(budget) = budget {
            run["position_budget"] = json!(budget);
        }
        let events = env.preview(run);
        let complete = events.last().unwrap().clone();
        assert_eq!(complete["event"], "complete", "{complete}");
        complete
    };
    let with = preview(Some(200_000));
    assert_eq!(created["latest"]["result"], with["result"]);
    assert_eq!(created["latest"]["counts"], with["counts"]);
    assert_eq!(plain["latest"]["result"], preview(None)["result"]);
    // The limit changes the run: the comparison above is not of two runs that agree anyway.
    assert_ne!(created["latest"]["result"], plain["latest"]["result"]);

    // What stands at the last day of that Preview is what the operation's detail shows: the
    // run of a start day needs no operation kept to give its orders and holdings.
    let stands = env.ok(
        "POST",
        "/api/strategies/preview/latest",
        Some(json!({"preview_id": with["preview_id"]})),
    );
    for key in [
        "decision_start",
        "decision_end",
        "result",
        "counts",
        "open_orders",
        "open_holdings",
        "trades",
        "settlements",
    ] {
        assert_eq!(stands[key], created["latest"][key], "{key}");
    }
    assert!(
        stands["result"]["equity_curve"]
            .as_array()
            .is_some_and(|c| !c.is_empty())
    );
    assert!(stands["open_holdings"].is_array() && stands["open_orders"].is_array());
    env.refused(
        "POST",
        "/api/strategies/preview/latest",
        json!({"preview_id": "none"}),
        409,
        "PREVIEW_EXPIRED",
    );

    // A Paper keeps none: refused, not ignored.
    env.refused(
        "POST",
        "/api/tradings",
        json!({
            "strategy_id": body["strategy_id"], "version": body["version"],
            "parameters": {"p": 14}, "from": sessions[20].to_string(), "initial_cash": "1000000",
            "commission_rate": 0.0, "slippage_bps": 10.0, "position_budget": 200_000,
            "human_confirmed": true,
        }),
        400,
        "POSITION_BUDGET_NOT_SUPPORTED",
    );
}

#[test]
fn an_operation_is_bound_to_a_paper_account_that_orders_within_the_accounts_budget() {
    use qrp_strategy::live::{AccountStore, BoundDraft};
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let last = sessions[sessions.len() - 1];
    let mut body = operation_body(&env, &sessions);
    body["human_confirmed"] = json!(true);
    body["max_positions"] = Value::Null;
    body["position_budget"] = Value::Null;
    body["from"] = json!(last.to_string());
    body["budget_jpy"] = json!("1000000");
    body.as_object_mut().unwrap().remove("follow");
    let accounts = AccountStore::new(&env.data_root());
    let account = |currency: &str, stage: u8, budget: Option<&str>| {
        let draft = BoundDraft {
            name: "ペーパー".into(),
            provider: "ibkr".into(),
            account: format!("DU{currency}{stage}{}", budget.unwrap_or("none")),
            currency: currency.into(),
            label: None,
            env: Some("PAPER".into()),
            stage,
            budget: budget.map(str::to_owned),
            hedging: false,
            ai_trading: false,
            consent_at: "2026-11-24T00:00:00Z".into(),
        };
        let saved = accounts.save(None, &draft, "2026-11-24T00:00:00Z").unwrap();
        saved.account_id().to_owned()
    };
    let on = |account_id: &str| {
        let mut body = body.clone();
        body["account"] = json!({"kind": "bound", "account_id": account_id});
        body
    };
    let (reads, dollars, paper) = (
        account("JPY", 1, Some("1500000")),
        account("USD", 3, Some("1500000")),
        // The account's own budget does not cap what an operation is allotted.
        account("JPY", 4, Some("500000")),
    );
    env.refused(
        "POST",
        "/api/operations",
        on(&reads),
        409,
        "ACCOUNT_STAGE_TOO_LOW",
    );
    env.refused(
        "POST",
        "/api/operations",
        on(&dollars),
        400,
        "ACCOUNT_CURRENCY_MISMATCH",
    );
    let mut unnamed = on(&paper);
    unnamed["account"] = json!({"kind": "bound"});
    env.refused("POST", "/api/operations", unnamed, 400, "INVALID_OPERATION");
    let mut unallotted = on(&paper);
    unallotted.as_object_mut().unwrap().remove("budget_jpy");
    env.refused(
        "POST",
        "/api/operations",
        unallotted,
        400,
        "INVALID_OPERATION",
    );
    // What an account traded is not made up afterwards.
    let mut earlier = on(&paper);
    earlier["from"] = json!(sessions[20].to_string());
    env.refused("POST", "/api/operations", earlier, 400, "INVALID_OPERATION");
    assert_eq!(
        env.ok("GET", "/api/operations", None)["operations"],
        json!([])
    );

    let created = env.ok("POST", "/api/operations", Some(on(&paper)));
    assert_eq!(created["account"]["kind"], "bound", "{created}");
    assert_eq!(created["account"]["account_id"], paper);
    assert_eq!(created["account"]["label"], "ペーパー");
    assert_eq!(created["account"]["initial_cash"], "1000000");
    // A save alone does not change what the account trades.
    assert_eq!(created["follow"], false);
    assert!(created["ledger"].is_array(), "{created}");
    assert_eq!(created["ledger_book"]["cash"], 1_000_000.0);
    assert_eq!(created["ledger_book"]["held"], json!({}));
    let id = created["operation_id"].as_str().unwrap();
    // The night's proposals are the computation's orders for the next open.
    let orders = created["latest"]["open_orders"].as_array().unwrap();
    let ledger = created["ledger"].as_array().unwrap();
    assert_eq!(ledger.len(), orders.len());
    for row in ledger {
        assert_eq!(row["kind"], "PROPOSED");
        assert_eq!(row["decision_day"], last.to_string());
        let client_id = row["client_id"].as_str().unwrap();
        assert!(
            client_id.starts_with(&format!("q.{id}.{last}.")),
            "{client_id}"
        );
    }
    // The account's proposals are read bundled by instrument; a person holds a BUY over or
    // passes on it, and takes the choice back, each a line added to the ledger.
    let path = format!("/api/accounts/{paper}/proposals");
    let read = env.ok("GET", &path, None);
    assert_eq!(read["decision_day"], last.to_string(), "{read}");
    assert_eq!(read["operations"][0]["operation_id"], id);
    assert_eq!(read["operations"][0]["current"], true);
    let bundles = read["instruments"].as_array().unwrap();
    assert_eq!(bundles.len(), ledger.len());
    let buy = bundles
        .iter()
        .find(|b| b["side"] == "BUY" && b["quantity"].as_u64() > Some(0))
        .expect("the fixture's last day proposes a BUY");
    assert_eq!(buy["choice"], "SEND");
    assert_eq!(buy["held_over_days"], 0);
    // The decision day's traded volume of a BUY, as the daily bars store it.
    assert!(
        buy["session_volume"].as_f64().is_some_and(|v| v > 0.0),
        "{buy}"
    );
    for sell in bundles.iter().filter(|b| b["side"] == "SELL") {
        assert!(sell.get("session_volume").is_none(), "{sell}");
    }
    // While the synthetic demo is shown, its invented volumes are not put beside a real
    // account's orders: none is read.
    let demo = env.data_root().join("demo");
    ingest(&demo);
    std::fs::write(demo.join("ACTIVE"), "").unwrap();
    let shown = env.ok("GET", &path, None);
    let in_demo = shown["instruments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["side"] == "BUY" && b["instrument_id"] == buy["instrument_id"])
        .unwrap()
        .clone();
    assert_eq!(in_demo["session_volume"], Value::Null, "{in_demo}");
    assert_eq!(
        in_demo["quantity"], buy["quantity"],
        "the orders are the same"
    );
    std::fs::remove_dir_all(&demo).unwrap();
    // Nothing re-run differently.
    assert_eq!(read["operations"][0]["restated"], Value::Null);
    assert_eq!(buy["orders"][0]["operation_id"], id);
    assert_eq!(buy["orders"][0]["state"], "PROPOSED");
    let instrument = buy["instrument_id"].as_str().unwrap();
    let choose = |choice: &str| {
        json!({
            "human_confirmed": true,
            "decision_day": last.to_string(),
            "instrument_id": instrument,
            "choice": choice,
        })
    };
    let choice_path = format!("{path}/choice");
    let bundle = |read: &Value| {
        read["instruments"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["side"] == "BUY" && b["instrument_id"] == instrument)
            .unwrap()
            .clone()
    };
    let held = bundle(&env.ok("POST", &choice_path, Some(choose("HOLD_OVER"))));
    assert_eq!(held["choice"], "HOLD_OVER");
    assert_eq!(held["quantity"], 0, "held over: nothing is sent");
    assert_eq!(held["orders"][0]["state"], "SKIPPED");
    assert_eq!(held["orders"][0]["reason"], "HELD_OVER");
    assert_eq!(held["orders"][0]["quantity"], buy["orders"][0]["quantity"]);
    let passed = bundle(&env.ok("POST", &choice_path, Some(choose("PASS"))));
    assert_eq!(passed["choice"], "PASS");
    // The same choice again writes nothing.
    env.ok("POST", &choice_path, Some(choose("PASS")));
    let back = bundle(&env.ok("POST", &choice_path, Some(choose("SEND"))));
    assert_eq!(back["choice"], "SEND");
    assert_eq!(back["quantity"], buy["quantity"]);
    let after = env.ok("GET", &format!("/api/operations/{id}"), None);
    assert_eq!(
        after["ledger"].as_array().unwrap().len(),
        ledger.len() + 3,
        "one line a change"
    );
    let mut unconfirmed = choose("PASS");
    unconfirmed["human_confirmed"] = json!(false);
    env.refused(
        "POST",
        &choice_path,
        unconfirmed,
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
    );
    env.refused("POST", &choice_path, choose("LATER"), 400, "INVALID_CHOICE");
    let mut stale = choose("PASS");
    stale["decision_day"] = json!(sessions[20].to_string());
    env.refused("POST", &choice_path, stale, 409, "PROPOSALS_MOVED_ON");
    let mut other = choose("PASS");
    other["instrument_id"] = json!("jp.nothing");
    env.refused("POST", &choice_path, other, 404, "PROPOSAL_NOT_FOUND");
    // An account without operations has nothing proposed.
    let empty = env.ok("GET", &format!("/api/accounts/{reads}/proposals"), None);
    assert_eq!(empty["decision_day"], Value::Null);
    assert_eq!(empty["instruments"], json!([]));

    // The live report gives the account's proposals as the account's own read does, and the
    // operation's book by its ledger.
    let report = env.ok("GET", "/api/live-report", None);
    assert_eq!(report["accounts"], json!([env.ok("GET", &path, None)]));
    let row = &report["operations"][0];
    assert_eq!(row["account"]["account_id"], paper);
    assert!(row["book"]["cash"].is_number(), "{report}");

    // A virtual operation has no ledger.
    let mut plain = body.clone();
    plain.as_object_mut().unwrap().remove("budget_jpy");
    plain["from"] = json!(sessions[20].to_string());
    let plain = env.ok("POST", "/api/operations", Some(plain));
    assert_eq!(plain["account"]["kind"], "virtual");
    assert!(plain.get("ledger").is_none(), "{plain}");
}

/// A script of the FX market (synthetic values only): long whenever flat, held three bars.
const FX_SCRIPT: &str = "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)
up = m.close > lag(m.close, 1)
entry(up, m.hour >= 9)
max_bars(3)
stop_loss(0.5)
";

#[test]
fn a_strategy_of_the_fx_market_is_saved_listed_and_tried_and_the_stock_runs_refuse_it() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    // Rising one-minute bars from 2024-03-18 09:00 in Japan, six hours of them.
    let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
    let bars: Vec<qrp_data::FxBar> = (0..360)
        .map(|m| {
            let level = 150.0 + m as f64 * 0.001;
            qrp_data::FxBar {
                open_time: first + m * qrp_data::FX_MINUTE_MICROS,
                bid: [level; 4],
                ask: [level + 0.002; 4],
            }
        })
        .collect();
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    more.add_fx_bars("USD_JPY", &bars).unwrap();
    more.publish().unwrap();

    // The editor's analysis: no diagnostics, the market, and the trial's keys.
    let analysis = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": FX_SCRIPT})),
    );
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert_eq!(analysis["market"], "fx");
    assert_eq!(analysis["fx"]["frame"], "m15");
    assert_eq!(analysis["fx"]["long"]["entry"], "(up) & (m.hour >= 9)");
    assert_eq!(analysis["fx"]["short"], Value::Null);
    // A wrong expression, and a statement the market does not have, are diagnostics.
    let wrong = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": FX_SCRIPT.replace("m.close > lag", "m.nothing > lag")})),
    );
    assert_eq!(wrong["diagnostics"].as_array().unwrap().len(), 1, "{wrong}");
    let wrong = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": format!("{FX_SCRIPT}universe(up)")})),
    );
    assert_eq!(wrong["diagnostics"][0]["code"], "STRATEGY_FX_SCRIPT");

    // Saved as any Strategy; the list says its market.
    let save =
        |script: String| json!({"name": "朝の順張り", "script": script, "human_confirmed": true});
    env.refused(
        "POST",
        "/api/strategies",
        save(format!("{FX_SCRIPT}universe(up)")),
        400,
        "STRATEGY_FX_SCRIPT",
    );
    let (status, _) = env.call(
        "POST",
        "/api/strategies",
        Some(save(FX_SCRIPT.replace("m.close > lag", "m.nothing > lag"))),
    );
    assert_eq!(status, 400);
    let saved = env.ok("POST", "/api/strategies", Some(save(FX_SCRIPT.into())));
    let id = saved["strategy_id"].as_str().unwrap().to_owned();
    let mut stock = definition();
    stock["name"] = json!("RSI");
    stock["human_confirmed"] = json!(true);
    let stock = env.ok("POST", "/api/strategies", Some(stock));
    let listed = env.ok("GET", "/api/strategies", None);
    let market = |of: &Value| {
        listed["strategies"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["strategy_id"] == of["strategy_id"])
            .unwrap()["versions"][0]["market"]
            .clone()
    };
    assert_eq!(market(&saved), "fx");
    assert_eq!(market(&stock), "jp");

    // The trial of the saved Strategy: the rules are the script's, the conditions the query's.
    let trial = |change: &dyn Fn(&mut Value)| {
        let mut query = json!({
            "kind": "fx_trial", "strategy": {"id": id},
            "from": "2024-03-18", "to": "2024-03-20", "slippage_bps": 0,
        });
        change(&mut query);
        env.call("POST", "/api/qql/run", Some(json!({"query": query})))
    };
    let (status, answer) = trial(&|_| {});
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["kind"], "fx_trial");
    assert!(answer["total_rows"].as_u64().unwrap() >= 4, "{answer}");
    assert_eq!(
        answer["summary"]["long"]["reasons"]["MAX_BARS"],
        answer["total_rows"]
    );
    // A script that is not saved, written in the query: the same trades, and the query kept
    // is the rules written out (it names no Strategy).
    let (status, unsaved) =
        trial(&|q| q["strategy"] = json!({"definition": {"script": FX_SCRIPT}}));
    assert_eq!(status, 200, "{unsaved}");
    assert!(unsaved["query"].get("strategy").is_none(), "{unsaved}");
    assert_eq!(unsaved["summary"], answer["summary"]);
    assert_eq!(unsaved["rows"], answer["rows"]);
    let mut by_hand = answer["query"].clone();
    by_hand.as_object_mut().unwrap().remove("strategy");
    assert_eq!(unsaved["query"], by_hand);
    for (wrong, code) in [
        (
            json!({"definition": {"script": FX_SCRIPT}, "id": id}),
            "QQL_INVALID_QUERY",
        ),
        (json!({"definition": {}}), "QQL_INVALID_QUERY"),
        (
            json!({"definition": {"script": format!("{FX_SCRIPT}universe(up)")}}),
            "STRATEGY_FX_SCRIPT",
        ),
        (
            json!({"definition": {"script": DECLARATIONS}}),
            "STRATEGY_MARKET_JP",
        ),
    ] {
        let (status, refused) = trial(&|q| q["strategy"] = wrong.clone());
        assert_eq!(status, 400, "{refused}");
        assert_eq!(refused["error"]["code"], code, "{refused}");
    }
    // A Strategy with the hours it trades in: its trial has them, as if the query wrote them.
    let timed_script = format!("{FX_SCRIPT}hours(entry = 09:00-11:00, flat = 12:00)\n");
    let checked = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": timed_script})),
    );
    assert_eq!(checked["diagnostics"], json!([]), "{checked}");
    let hours = json!({"entry_jst": [["09:00", "11:00"]], "flat_jst": "12:00"});
    assert_eq!(checked["fx"]["hours"], hours);
    let wrong = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": format!("{FX_SCRIPT}hours(flat = 25:00)\n")})),
    );
    assert_eq!(wrong["diagnostics"].as_array().unwrap().len(), 1, "{wrong}");
    let timed = env.ok(
        "POST",
        "/api/strategies",
        Some(json!({"name": "時間帯つき", "script": timed_script, "human_confirmed": true})),
    );
    let run_of = |strategy: &Value, hours: Option<&Value>| {
        let mut query = json!({
            "kind": "fx_trial", "strategy": {"id": strategy},
            "from": "2024-03-18", "to": "2024-03-20", "slippage_bps": 0,
        });
        if let Some(hours) = hours {
            query["hours"] = hours.clone();
        }
        env.call("POST", "/api/qql/run", Some(json!({"query": query})))
    };
    let (status, by_script) = run_of(&timed["strategy_id"], None);
    assert_eq!(status, 200, "{by_script}");
    assert_eq!(by_script["query"]["hours"], hours);
    assert!(
        by_script["outside_hours"].as_u64().unwrap() > 0,
        "{by_script}"
    );
    // The same rules without the statement, the hours written in the query: the same trades.
    let (status, by_query) = run_of(&json!(id), Some(&hours));
    assert_eq!(status, 200, "{by_query}");
    assert_eq!(by_script["rows"], by_query["rows"]);
    assert_eq!(by_script["summary"], by_query["summary"]);
    assert_ne!(by_script["rows"], answer["rows"]);
    // Other hours than the script's are not the Strategy's.
    let (status, refused) = run_of(&timed["strategy_id"], Some(&json!({"flat_jst": "13:00"})));
    assert_eq!(status, 400, "{refused}");

    // A Strategy that names no pair: the same rules, the pair is the query's.
    let pairless = FX_SCRIPT.replace("asset = gmo.fx.usdjpy.m1, ", "");
    assert_ne!(pairless, FX_SCRIPT);
    let checked = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": pairless})),
    );
    assert_eq!(checked["diagnostics"], json!([]), "{checked}");
    assert_eq!(checked["fx"]["asset"], Value::Null);
    let shared = env.ok(
        "POST",
        "/api/strategies",
        Some(json!({"name": "全ペア", "script": pairless, "human_confirmed": true})),
    );
    let shared_id = shared["strategy_id"].as_str().unwrap();
    let listed = env.ok("GET", "/api/strategies", None);
    let fx_of = |of: &str| {
        listed["strategies"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["strategy_id"] == of)
            .unwrap()["versions"][0]["fx"]
            .clone()
    };
    let names = json!({"parameters": [], "variables": [{"name": "up", "comment": null}]});
    let with_names = |mut fx: Value| {
        fx["parameters"] = names["parameters"].clone();
        fx["variables"] = names["variables"].clone();
        fx
    };
    assert_eq!(
        fx_of(shared_id),
        with_names(json!({"asset": null, "frame": "m15"}))
    );
    assert_eq!(
        fx_of(&id),
        with_names(json!({"asset": "gmo.fx.usdjpy.m1", "frame": "m15"}))
    );
    // A script with `$name: number` and `@comment` is the script with the numbers written
    // in: the same keys of the trial, and the names and comments beside them.
    let named = FX_SCRIPT
        .replace(
            "up = ",
            "@comment \"持つ足の数の上限\"\n$hold: 3\n$stop: 0.5\n@comment \"前の足より高い\"\nup = ",
        )
        .replace("max_bars(3)", "max_bars($hold)")
        .replace("stop_loss(0.5)", "stop_loss($stop)");
    let checked = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": named})),
    );
    assert_eq!(checked["diagnostics"], json!([]), "{checked}");
    assert_eq!(checked["fx"], analysis["fx"]);
    assert_eq!(analysis["parameters"], json!([]));
    assert_eq!(
        checked["parameters"],
        json!([
            {"name": "hold", "value": 3, "comment": "持つ足の数の上限"},
            {"name": "stop", "value": 0.5, "comment": null},
        ])
    );
    assert_eq!(
        checked["variables"],
        json!([{"name": "up", "comment": "前の足より高い"}])
    );
    let unknown = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": named.replace("$hold: 3\n", "")})),
    );
    assert_eq!(unknown["diagnostics"][0]["code"], "STRATEGY_FX_SCRIPT");
    let shared_trial = |asset: Option<&str>| {
        let mut query = json!({
            "kind": "fx_trial", "strategy": {"id": shared_id},
            "from": "2024-03-18", "to": "2024-03-20", "slippage_bps": 0,
        });
        if let Some(asset) = asset {
            query["asset"] = json!(asset);
        }
        env.call("POST", "/api/qql/run", Some(json!({"query": query})))
    };
    let (status, refused) = shared_trial(None);
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["error"]["code"], "QQL_INVALID_QUERY");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("ペアを決めていません"),
        "{refused}"
    );
    let (status, on_pair) = shared_trial(Some("gmo.fx.usdjpy.m1"));
    assert_eq!(status, 200, "{on_pair}");
    // The same trades as the Strategy that names the pair.
    assert_eq!(on_pair["total_rows"], answer["total_rows"]);
    assert_eq!(on_pair["summary"], answer["summary"]);

    // The saved Strategy searched with nothing said of what to vary (`auto`): the numbers
    // of its script are the names, and what was decided is said first.
    let searched = |change: &dyn Fn(&mut Value)| {
        let mut query = json!({
            "kind": "fx_trial_vary", "strategy": {"id": shared_id},
            "asset": "gmo.fx.usdjpy.m1", "auto": {"runs": 12},
            "from": "2024-03-18", "to": "2024-03-20", "slippage_bps": 0,
        });
        change(&mut query);
        env.call("POST", "/api/qql/run", Some(json!({"query": query})))
    };
    let (status, found) = searched(&|_| {});
    assert_eq!(status, 200, "{found}");
    assert_eq!(
        found["auto"]["names"]["rows"],
        json!([
            ["stop_loss", 0.5, 0.25, 1.0, false, ["long.stop_loss"]],
            ["max_bars", 3.0, 2.0, 6.0, true, ["long.max_bars"]],
        ])
    );
    assert_eq!(found["auto"]["strategy"]["id"], shared_id);
    assert_eq!(found["auto"]["hold_from"], "2024-03-19");
    // The hour and the 1 of `lag(…, 1)` are left as written, with why.
    assert_eq!(
        found["auto"]["left_out"]["rows"].as_array().unwrap().len(),
        2
    );
    // The query kept is the one written out: it names no Strategy and can be changed by hand.
    assert!(found["query"].get("strategy").is_none());
    assert!(found["query"].get("auto").is_none());
    assert_eq!(found["query"]["long"]["max_bars"], "max_bars");
    assert_eq!(found["query"]["hold"]["from"], "2024-03-19T00:00+09:00");
    assert!(found["runs"]["rows"].as_array().unwrap().len() >= 2);
    let (status, again) = env.call(
        "POST",
        "/api/qql/run",
        Some(json!({"query": found["query"]})),
    );
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["runs"], found["runs"]);
    assert!(again.get("auto").is_none());
    // Only the names asked for; and a Strategy is searched only with `auto`.
    let (status, one) = searched(&|q| q["auto"] = json!({"names": ["max_bars"], "runs": 4}));
    assert_eq!(status, 200, "{one}");
    assert_eq!(one["query"]["vary"].as_array().unwrap().len(), 1);
    assert_eq!(one["query"]["long"]["stop_loss"], 0.5);
    let (status, refused) = searched(&|q| {
        q.as_object_mut().unwrap().remove("auto");
        q["vary"] = json!([{"name": "n", "values": [2, 3]}]);
    });
    assert_eq!(status, 400, "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("auto と一緒に"),
        "{refused}"
    );

    // A script that declares parameters is searched over those alone, in the ranges it
    // declares; the numbers written in its rules are not picked up.
    let declared = FX_SCRIPT
        .replace("up = ", "@range 2..5\n$hold: 3\n$stop: 0.5\n$up: 1\nup = ")
        .replace("lag(m.close, 1)", "lag(m.close, $up)")
        .replace("max_bars(3)", "max_bars($hold)")
        .replace("stop_loss(0.5)", "stop_loss($stop)");
    let declared = env.ok(
        "POST",
        "/api/strategies",
        Some(json!({"name": "宣言つき", "script": declared, "human_confirmed": true})),
    );
    let (status, found) = env.call(
        "POST",
        "/api/qql/run",
        Some(json!({"query": {
            "kind": "fx_trial_vary", "strategy": {"id": declared["strategy_id"]},
            "auto": {"runs": 12, "names": ["hold", "stop"]},
            "from": "2024-03-18", "to": "2024-03-20", "slippage_bps": 0,
        }})),
    );
    assert_eq!(status, 200, "{found}");
    assert_eq!(found["auto"]["names_from"], "parameters");
    assert_eq!(
        found["auto"]["names"]["rows"],
        json!([
            ["hold", 3.0, 2.0, 5.0, true, ["parameter"]],
            ["stop", 0.5, 0.25, 1.0, false, ["parameter"]],
        ])
    );
    // `$up` is a variable's name too: it is read as `up_p`, and left at its value here.
    assert_eq!(found["auto"]["left_out"]["rows"][0][0], "up_p");
    assert_eq!(found["query"]["let"]["up"], "m.close > lag(m.close, (1))");
    assert_eq!(found["query"]["long"]["max_bars"], "hold");

    // The same rules on two pairs at once: each pair's own trial, and their sums.
    let shifted: Vec<qrp_data::FxBar> = bars
        .iter()
        .map(|bar| qrp_data::FxBar {
            open_time: bar.open_time,
            bid: bar.bid.map(|v| v + 10.0),
            ask: bar.ask.map(|v| v + 10.0),
        })
        .collect();
    let mut more = plane.ingest().unwrap();
    more.add_fx_bars("EUR_JPY", &shifted).unwrap();
    more.publish().unwrap();
    let pairs_query = |change: &dyn Fn(&mut Value)| {
        let mut query = json!({
            "kind": "fx_trial_pairs", "strategy": {"id": shared_id},
            "assets": ["gmo.fx.usdjpy.m1", "gmo.fx.eurjpy.m1"],
            "from": "2024-03-18", "to": "2024-03-20", "slippage_bps": 0,
        });
        change(&mut query);
        env.call("POST", "/api/qql/run", Some(json!({"query": query})))
    };
    let (status, both) = pairs_query(&|_| {});
    assert_eq!(status, 200, "{both}");
    assert_eq!(both["kind"], "fx_trial_pairs");
    let of = |pair: &str| {
        both["pairs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["pair"] == pair)
            .unwrap_or_else(|| panic!("{pair} in {both}"))
            .clone()
    };
    // A pair's part is what its own trial says.
    assert_eq!(of("USD_JPY")["summary"], answer["summary"]);
    assert_eq!(of("USD_JPY")["trades"], answer["total_rows"]);
    let trades = |v: &Value| v["summary"]["all"]["trades"].as_u64().unwrap();
    let pips = |v: &Value| v["summary"]["all"]["sum_pips"].as_f64().unwrap();
    assert_eq!(
        trades(&both),
        trades(&of("USD_JPY")) + trades(&of("EUR_JPY"))
    );
    assert!((pips(&both) - pips(&of("USD_JPY")) - pips(&of("EUR_JPY"))).abs() < 1e-9);
    assert_eq!(both["summary"]["short"], Value::Null);
    let monthly: u64 = both["monthly"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row[1].as_u64().unwrap())
        .sum();
    assert_eq!(monthly, trades(&both));
    // The order written does not make another query; what shapes a list of trades is refused.
    let (_, turned) = pairs_query(&|q| {
        q["assets"] = json!(["gmo.fx.eurjpy.m1", "gmo.fx.usdjpy.m1"]);
    });
    assert_eq!(turned["query_id"], both["query_id"], "{turned}");
    for (change, code) in [
        (json!({"limit": 10}), "QQL_INVALID_QUERY"),
        (json!({"asset": "gmo.fx.usdjpy.m1"}), "QQL_INVALID_QUERY"),
        (json!({"assets": []}), "QQL_INVALID_QUERY"),
        (
            json!({"assets": ["gmo.fx.usdjpy.m1", "gmo.fx.usdjpy.m1"]}),
            "QQL_INVALID_QUERY",
        ),
        (
            json!({"assets": ["gmo.fx.xxxjpy.m1"]}),
            "FX_ASSET_NOT_FOUND",
        ),
    ] {
        let (status, refused) = pairs_query(&|q| {
            for (key, value) in change.as_object().unwrap() {
                q[key] = value.clone();
            }
        });
        assert_eq!(status, 400, "{change} {refused}");
        assert_eq!(refused["error"]["code"], code, "{change}");
    }
    // A Strategy that names its pair is not run on another.
    let (status, refused) = pairs_query(&|q| q["strategy"] = json!({"id": id}));
    assert_eq!(status, 400, "{refused}");

    let run_id = answer["run_id"].as_str().unwrap();
    // Read again from its history: the query names the Strategy's version and the rules used.
    let again = env.ok("GET", &format!("/api/qql/runs/{run_id}"), None);
    assert_eq!(again["query"]["strategy"], json!({"id": id, "version": 1}));
    assert_eq!(again["query"]["frame"], "m15");
    assert_eq!(again["query"]["long"]["max_bars"], 3);
    assert_eq!(again["result"]["total_rows"], answer["total_rows"]);
    assert_eq!(again["result_digest"], answer["result_digest"]);
    let day = env.ok(
        "GET",
        &format!("/api/qql/runs/{run_id}/fx_day/2024-03-18"),
        None,
    );
    assert_eq!(day["bars"]["rows"].as_array().unwrap().len(), 360);
    assert_eq!(
        day["trades"].as_array().unwrap().len() as u64,
        answer["total_rows"].as_u64().unwrap()
    );
    assert!(day["trades"][0]["stop_price"].is_number());
    // The same rules written in the query give the same result, under another id (it does
    // not name the Strategy).
    let mut written = again["query"].clone();
    written.as_object_mut().unwrap().remove("strategy");
    let direct = env.ok("POST", "/api/qql/run", Some(json!({"query": written})));
    assert_eq!(direct["result_digest"], answer["result_digest"]);
    assert_ne!(direct["query_id"], answer["query_id"]);
    // A rule written beside the Strategy must be its own; the stock market's Strategy and a
    // version that is not there are refused.
    let (status, refused) = trial(&|q| q["frame"] = json!("h1"));
    assert_eq!(
        (status, refused["error"]["code"].as_str()),
        (400, Some("QQL_INVALID_QUERY"))
    );
    let (status, same) = trial(&|q| q["frame"] = json!("m15"));
    assert_eq!(status, 200, "{same}");
    let (_, refused) = trial(&|q| q["strategy"] = json!({"id": stock["strategy_id"]}));
    assert_eq!(refused["error"]["code"], "STRATEGY_MARKET_JP", "{refused}");
    let (_, refused) = trial(&|q| q["strategy"] = json!({"id": id, "version": 9}));
    assert_eq!(refused["error"]["code"], "STRATEGY_NOT_FOUND", "{refused}");

    // The runs of the stock market say which market the Strategy is of.
    let conditions = json!({
        "strategy_id": id, "version": 1, "parameters": {},
        "from": sessions[20].to_string(), "to": sessions[30].to_string(),
        "initial_cash": "1000000", "commission_rate": 0.0, "slippage_bps": 10.0,
        "target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1,
        "budget_follows_cash": false, "max_positions": null, "human_confirmed": true,
    });
    env.refused(
        "POST",
        "/api/strategies/preview",
        conditions.clone(),
        400,
        "STRATEGY_MARKET_FX",
    );
    let mut operation = conditions.clone();
    operation["account"] = json!({"kind": "virtual", "initial_cash": "1000000"});
    env.refused(
        "POST",
        "/api/operations",
        operation,
        400,
        "STRATEGY_MARKET_FX",
    );
    env.refused(
        "POST",
        "/api/tradings",
        conditions,
        400,
        "STRATEGY_MARKET_FX",
    );
    let (status, refused) = env.call(
        "POST",
        "/api/qql/run",
        Some(json!({"query": {
            "kind": "instruments", "strategy": {"id": id, "version": 1},
            "period": {"from": sessions[20].to_string(), "to": sessions[30].to_string()},
        }})),
    );
    // A QQL run names the code in its message (it refuses a definition it cannot read).
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["error"]["code"], "INVALID_DEFINITION");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("STRATEGY_MARKET_FX"),
        "{refused}"
    );
}

#[test]
fn an_operation_is_stopped_one_way_and_deleted_only_after_the_stop() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let mut create = operation_body(&env, &sessions);
    create["human_confirmed"] = json!(true);
    env.ok("POST", "/api/operations", Some(create));

    // Deleting a running operation is refused.
    let confirm = json!({"human_confirmed": true});
    env.refused(
        "POST",
        "/api/operations/o1/delete",
        confirm.clone(),
        409,
        "OPERATION_ACTIVE",
    );
    env.refused(
        "POST",
        "/api/operations/o1/stop",
        json!({}),
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
    );

    // A settings request that changes nothing appends nothing; a priority change does.
    let same = env.ok(
        "POST",
        "/api/operations/o1/settings",
        Some(json!({"priority": 1, "human_confirmed": true})),
    );
    assert_eq!(same["settings_history"], json!([]));
    env.refused(
        "POST",
        "/api/operations/o1/settings",
        json!({"budget_jpy": "500000", "human_confirmed": true}),
        400,
        "OPERATION_SETTING_NOT_SUPPORTED",
    );
    let moved = env.ok(
        "POST",
        "/api/operations/o1/settings",
        Some(json!({"priority": 3, "memo": "並びを変える", "human_confirmed": true})),
    );
    assert_eq!(moved["priority"], 3);
    assert_eq!(moved["settings_version"], 2);
    let history = moved["settings_history"].as_array().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["changes"]["priority"], json!([1, 3]));
    assert_eq!(history[0]["source"], "manual");
    assert_eq!(history[0]["memo"], "並びを変える");
    // The change applies from the day after the last recorded day, never backwards.
    let last = sessions[sessions.len() - 1];
    assert_eq!(history[0]["effective_from"], last.next().to_string());

    let stopped = env.ok("POST", "/api/operations/o1/stop", Some(confirm.clone()));
    assert!(stopped["stopped_at"].is_string());
    assert_eq!(stopped["batch_enabled"], false);
    assert_eq!(stopped["state"], "STOPPED");
    assert_eq!(stopped["journal"].as_array().unwrap().len(), 1);
    assert_eq!(stopped["settings_version"], 3);
    // The stop is one way.
    env.refused(
        "POST",
        "/api/operations/o1/settings",
        json!({"batch_enabled": true, "human_confirmed": true}),
        409,
        "CANNOT_RESUME_VIRTUAL",
    );
    // Stopping again keeps the first time.
    let again = env.ok("POST", "/api/operations/o1/stop", Some(confirm.clone()));
    assert_eq!(again["stopped_at"], stopped["stopped_at"]);
    assert_eq!(again["settings_history"].as_array().unwrap().len(), 2);

    let deleted = env.ok("POST", "/api/operations/o1/delete", Some(confirm.clone()));
    assert_eq!(deleted["deleted"], "o1");
    assert_eq!(
        env.ok("GET", "/api/operations", None)["operations"],
        json!([])
    );
    let (status, _) = env.call("GET", "/api/operations/o1", None);
    assert_eq!(status, 404);
    env.refused(
        "POST",
        "/api/operations/o1/delete",
        confirm,
        404,
        "OPERATION_NOT_FOUND",
    );
}

#[test]
fn the_stop_of_an_advance_is_told_as_it_is_in_the_row_and_the_list() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let mut create = operation_body(&env, &sessions);
    create["human_confirmed"] = json!(true);
    // The start day after the Data Plane's last day leaves no period to check: refused as a
    // Preview of it is.
    create["from"] = json!(sessions[sessions.len() - 1].next().to_string());
    env.refused(
        "POST",
        "/api/operations",
        create.clone(),
        400,
        "PRIMARY_POPULATION_PERIOD_EMPTY",
    );
    assert_eq!(
        env.ok("GET", "/api/operations", None)["operations"],
        json!([])
    );

    // Nothing in the notice before a stop; then a stopped advance's status says where and what.
    create["from"] = json!(sessions[20].to_string());
    let running = env.ok("POST", "/api/operations", Some(create));
    assert_eq!(running["operation_id"], "o1");
    assert_eq!(running["notice"], Value::Null);
    let dir = env.data_root().join("operations/o1");
    assert!(dir.join("journal.ndjson").exists());
    // Hand-written status of a stopped advance (the store's own record of one).
    std::fs::write(
        dir.join("status.json"),
        serde_json::to_vec(&json!({
            "state": "stopped", "at": "2024-03-30T10:00:00Z", "build_id": "a",
            "last_success_day": sessions[sessions.len() - 2].to_string(),
            "error": {"code": "ORDER_SHARE_FACTOR_UNAVAILABLE", "message": "no factor row",
                      "session": sessions[sessions.len() - 1].to_string(), "in_decision": false},
        }))
        .unwrap(),
    )
    .unwrap();
    let stopped = env.ok("GET", "/api/operations/o1", None);
    let notice = &stopped["notice"];
    assert_eq!(notice["operation_id"], "o1", "{stopped}");
    assert_eq!(notice["stop"]["code"], "ORDER_SHARE_FACTOR_UNAVAILABLE");
    assert_eq!(
        notice["stop"]["day"],
        sessions[sessions.len() - 1].to_string()
    );
    assert_eq!(notice["stop"]["in_decision"], false);
    assert!(
        notice["stop"]["next_check"]
            .as_str()
            .unwrap()
            .contains("係数")
    );
    assert_eq!(notice["degraded"], json!([]));
    // The list carries the same notice; the state is not a verdict on the stop.
    let listed = env.ok("GET", "/api/operations", None);
    assert_eq!(listed["operations"][0]["notice"], *notice);
    assert_eq!(listed["operations"][0]["state"], "RUNNING");
}

/// Adds `fins/earnings-date` rows to the Data Plane `ingest` built (published on their `PubDate`).
fn add_schedules(data_root: &std::path::Path, sessions: &[Date], rows: &[Value]) {
    let plane = DataPlane::new(data_root);
    let mut ingest = plane.ingest().unwrap();
    let pairs: Vec<(Date, Option<Date>)> = (0..sessions.len())
        .map(|k| (sessions[k], k.checked_sub(1).map(|j| sessions[j])))
        .collect();
    let announced = json!({ "data": rows }).to_string();
    let empty = json!({ "data": [] }).to_string();
    ingest
        .add_fins(&[empty.as_bytes()], &[announced.as_bytes()], &pairs)
        .unwrap();
    ingest.publish().unwrap();
}

#[test]
fn the_earnings_calendar_lists_the_dates_known_on_the_last_day_of_the_data() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let last = sessions[sessions.len() - 1];
    assert_eq!(last.to_string(), "2024-03-29");
    let row = |code: &str, published: &str, quarter: &str, scheduled: &str| {
        json!({"Code": code, "PubDate": published, "SchDate": scheduled, "FQName": quarter,
               "FYE": "0331"})
    };
    add_schedules(
        &env.data_root(),
        &sessions,
        &[
            // Inside the default span (2024-03-29 to 2024-04-29).
            row("72030", "2024-03-01", "1Q", "2024-04-12"),
            row("67580", "2024-03-04", "FY", "2024-04-26"),
            // Before the last day, and after the span.
            row("99840", "2024-03-01", "FY", "2024-03-20"),
            row("40630", "2024-03-01", "FY", "2024-05-10"),
            // Announced, then undecided: no date.
            row("83060", "2024-03-01", "FY", "2024-04-10"),
            row("83060", "2024-03-20", "FY", ""),
            // Published after the last day of the data: not known on it.
            row("94320", "2024-04-05", "FY", "2024-04-20"),
        ],
    );
    let answer = env.ok("POST", "/api/earnings-calendar", Some(json!({})));
    assert_eq!(answer["data_last_day"], "2024-03-29", "{answer}");
    assert_eq!(answer["from"], "2024-03-29");
    assert_eq!(answer["to"], "2024-04-29");
    let events = answer["events"].as_array().unwrap();
    let got: Vec<(String, String, String)> = events
        .iter()
        .map(|e| {
            (
                e["code"].as_str().unwrap().to_owned(),
                e["quarter"].as_str().unwrap().to_owned(),
                e["date"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("72030".to_owned(), "1q".to_owned(), "2024-04-12".to_owned()),
            ("67580".to_owned(), "fy".to_owned(), "2024-04-26".to_owned()),
        ],
        "{answer}"
    );
    assert_eq!(events[0]["name"], "会社0");
    assert_eq!(events[0]["listed_on_last_day"], true);
    // 2024-03-29 (Fri) to 2024-04-12 (Fri): the ten weekdays 4/1 to 4/12 (none is a holiday).
    assert_eq!(events[0]["sessions_until"], 10);
    assert_eq!(events[0]["instrument_id"], "JP_7203");

    // A wider span and a choice of instruments (an id and a 4-digit code); an unknown one.
    let asked = env.ok(
        "POST",
        "/api/earnings-calendar",
        Some(json!({"to": "2024-06-30", "instruments": ["JP_4063", "99840", "0000"]})),
    );
    let codes: Vec<&str> = asked["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["40630"], "{asked}");
    assert_eq!(asked["unknown_instruments"], json!(["0000"]));

    // A reversed span is refused.
    let refused = env.call(
        "POST",
        "/api/earnings-calendar",
        Some(json!({"from": "2024-04-02", "to": "2024-04-01"})),
    );
    assert_eq!(refused.0, 400);
}

#[test]
fn calendar_check_compares_the_rule_calendar_with_the_calendar_the_data_plane_holds() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    // Only reads: a line with the span and the number of days that differ, whatever they are.
    let said = env.qrp(&["calendar-check", "--limit", "5"]);
    assert!(
        said.starts_with("calendar-check: the Data Plane's calendar "),
        "{said}"
    );
    assert!(said.contains(&sessions[0].to_string()), "{said}");
    assert!(said.contains("differs on "), "{said}");
}

#[test]
fn export_lake_writes_the_price_relations_for_the_cross_check_and_refuses_a_used_directory() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let out = env.dir.path().join("lake");
    let said = env.qrp(&["export-lake", "--out", out.to_str().unwrap()]);
    assert!(said.contains("daily_market"), "{said}");
    let rows = |name: &str| fs::read_to_string(out.join(name)).unwrap().lines().count();
    assert!(rows("daily_market.ndjson") >= sessions.len());
    assert!(rows("calendar.ndjson") >= sessions.len());
    assert!(rows("daily_adjustment.ndjson") >= sessions.len());
    assert!(rows("classification.ndjson") >= 1);
    let readme = fs::read_to_string(out.join("README.txt")).unwrap();
    assert!(
        readme.starts_with("これは J-Quants のデータの複製です"),
        "{readme}"
    );
    // A directory that has files is not overwritten.
    let output = Command::new(env!("CARGO_BIN_EXE_quantsdig"))
        .args(["export-lake", "--out", out.to_str().unwrap()])
        .env("QRP_HOME", env.dir.path().join("home"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    // Without --out, under QRP_HOME.
    let default = env.qrp(&["export-lake", "--to", &sessions[10].to_string()]);
    assert!(
        default.contains(
            env.dir
                .path()
                .join("home")
                .join("exports")
                .to_str()
                .unwrap()
        ),
        "{default}"
    );
}

#[test]
fn the_runspec_of_a_saved_version_has_its_expanded_definition_parameters_and_features() {
    let env = Env::start();
    // A Feature the Strategy calls (its parameter `$N` defaults to 3).
    env.ok(
        "POST",
        "/api/features",
        Some(json!({
            "name": "dip", "description": "dip", "purpose": "x",
            "source": "$N:3\ninput primary c: equity_bar\nc.close < rolling_mean(c.close, $N) * 0.98",
            "human_confirmed": true,
        })),
    );
    let mut save = json!({
        "declarations": "$w: 5\nimport primary jquants.equity.daily as s markets 111",
        "filter": "dip(s, N=$w)",
        "entry": "",
        "exit": "s.close > rolling_mean(s.close, $w)",
    });
    save["name"] = json!("dip");
    save["description"] = json!("dip");
    save["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(save));
    let id = saved["strategy_id"].as_str().unwrap().to_owned();

    let ask = |parameters: Value| {
        json!({"strategy_id": id, "version": 1,
               "period": {"from": "2024-06-03", "to": "2024-06-24"}, "parameters": parameters,
               "max_positions": null})
    };
    let spec = env.ok(
        "POST",
        "/api/strategies/runspec",
        Some(ask(json!({"w": 3}))),
    );
    assert_eq!(spec["format"], "runspec/v1");
    assert_eq!(spec["strategy"], json!({"id": id, "version": 1}));
    assert_eq!(spec["build_id"], "a");
    assert_eq!(
        spec["settings"],
        json!({"from": "2024-06-03", "to": "2024-06-24", "markets": [111],
               "price_band": null, "parameters": {"w": 3}, "max_positions": null})
    );
    // The Feature call is expanded in the definition (the argument becomes the Strategy's `$w`)
    // and the saved Feature is in `before`.
    let definition = &spec["definition"];
    assert_eq!(
        definition["filter"],
        "(s.close < rolling_mean(s.close, $w) * 0.98)"
    );
    assert_eq!(definition["entry"], "");
    assert_eq!(definition["exit"], "s.close > rolling_mean(s.close, $w)");
    assert_eq!(definition["entry_threshold"], 1.0);
    assert_eq!(spec["before"]["features"][0]["name"], "dip");
    assert_eq!(spec["before"]["features"][0]["version"], 1);
    assert!(
        spec["before"]["script"]
            .as_str()
            .unwrap()
            .contains("dip(s, N=$w)")
    );
    // Without the request's value, the declared default; an undeclared one is refused.
    let default = env.ok("POST", "/api/strategies/runspec", Some(ask(Value::Null)));
    assert_eq!(default["settings"]["parameters"], json!({"w": 5}));
    // A Strategy with a price band (either side may be open): the band is a field of the
    // settings, as `markets` is, and is in the declarations as written.
    let mut banded = json!({
        "declarations": "$w: 5\nimport primary jquants.equity.daily as s markets 111 price 500..5000",
        "entry": "", "exit": "s.close > rolling_mean(s.close, $w)",
        "name": "band", "description": "band", "human_confirmed": true,
    });
    banded["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(banded));
    let spec = env.ok(
        "POST",
        "/api/strategies/runspec",
        Some(json!({"strategy_id": saved["strategy_id"], "version": 1,
                    "period": {"from": "2024-06-03", "to": "2024-06-24"}, "max_positions": null})),
    );
    assert_eq!(
        spec["settings"]["price_band"],
        json!({"min": 500.0, "max": 5000.0})
    );
    assert_eq!(spec["settings"]["markets"], json!([111]));
    assert!(
        spec["definition"]["declarations"]
            .as_str()
            .unwrap()
            .contains("price 500..5000")
    );
    env.refused(
        "POST",
        "/api/strategies/runspec",
        ask(json!({"nope": 1})),
        400,
        "INVALID_RUNSPEC",
    );
    // The run's holding limit is named (null for none); the runspec carries it in `settings`.
    env.refused(
        "POST",
        "/api/strategies/runspec",
        json!({"strategy_id": id, "version": 1,
               "period": {"from": "2024-06-03", "to": "2024-06-24"}}),
        400,
        "RUN_CONDITIONS_REQUIRED",
    );
    let limited = env.ok(
        "POST",
        "/api/strategies/runspec",
        Some(json!({"strategy_id": id, "version": 1,
                    "period": {"from": "2024-06-03", "to": "2024-06-24"}, "max_positions": 4})),
    );
    assert_eq!(limited["settings"]["max_positions"], 4);
    env.refused(
        "POST",
        "/api/strategies/runspec",
        json!({"strategy_id": id, "version": 9,
               "period": {"from": "2024-06-03", "to": "2024-06-24"}, "max_positions": null}),
        404,
        "STRATEGY_NOT_FOUND",
    );
}

#[test]
fn a_version_saved_before_scripts_stays_in_the_list_as_unreadable_and_the_others_are_served() {
    let env = Env::start();
    let mut save = definition();
    save["name"] = json!("RSI");
    save["human_confirmed"] = json!(true);
    let good = env.ok("POST", "/api/strategies", Some(save));
    // A second version of another Strategy, written as it was before scripts (no `script`).
    let dir = env.data_root().join("strategies/s2");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("1.json"),
        serde_json::to_vec(&json!({
            "strategy_id": "s2", "version": 1, "description": "旧い形式",
            "declarations": "import primary jquants.equity.daily as s",
            "filter": null, "entry": "s.close", "exit": "s.close < 1",
            "entry_threshold": {"Value": 0.4}, "saved_at": "2026-10-01T00:00:00Z",
        }))
        .unwrap(),
    )
    .unwrap();
    // The same Strategy with a readable version after it.
    let listed = env.ok("GET", "/api/strategies", None);
    let rows = listed["strategies"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{listed}");
    assert_eq!(rows[0]["strategy_id"], good["strategy_id"]);
    assert_eq!(rows[0]["unreadable"], json!([]));
    assert_eq!(rows[0]["versions"].as_array().unwrap().len(), 1);
    assert_eq!(rows[1]["strategy_id"], "s2");
    assert_eq!(rows[1]["versions"], json!([]));
    assert_eq!(rows[1]["unreadable"][0]["version"], 1);
    assert_eq!(rows[1]["unreadable"][0]["code"], "STRATEGY_FORMAT_OUTDATED");
    assert!(
        rows[1]["unreadable"][0]["message"]
            .as_str()
            .unwrap()
            .contains("quantsdig upgrade-strategies")
    );
    // Asking for that version itself is a 409 that says so, not a 500; no path in it.
    let (status, body) = env.call(
        "POST",
        "/api/strategies/runspec",
        Some(json!({"strategy_id": "s2", "version": 1,
                    "period": {"from": "2024-06-03", "to": "2024-06-24"}, "max_positions": null})),
    );
    assert_eq!(
        (status, body["error"]["code"].as_str()),
        (409, Some("STRATEGY_VERSION_UNREADABLE")),
        "{body}"
    );
    assert!(!body.to_string().contains(env.data_root().to_str().unwrap()));
    // The readable Strategy is still served.
    env.ok("POST", "/api/strategies/analyze", Some(definition()));
}

#[test]
fn cross_check_emit_writes_the_engine_side_and_diff_of_it_with_itself_is_empty() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let spec = json!({
        "format": "runspec/v1", "strategy": {"id": "x1", "version": 1}, "build_id": "a",
        "settings": {"from": sessions[20].to_string(), "to": sessions[sessions.len() - 1].to_string(),
                     "markets": null, "parameters": {"p": 5}},
        "definition": {
            "declarations": "$p: 5\nimport primary jquants.equity.daily as s",
            "filter": "s.close < rolling_mean(s.close, $p) * 0.99", "entry": "", "selection": null,
            "exit": "s.close > rolling_mean(s.close, $p)", "exit1": null, "exit_signal": null,
            "exit_threshold": null, "entry_threshold": 1.0, "exit1_ratio": null,
        },
    });
    let file = env.dir.path().join("runspec.json");
    fs::write(&file, spec.to_string()).unwrap();
    let (a, b) = (env.dir.path().join("a"), env.dir.path().join("b"));
    for dir in [&a, &b] {
        let said = env.qrp(&[
            "cross-check-emit",
            "--runspec",
            file.to_str().unwrap(),
            "--out",
            dir.to_str().unwrap(),
        ]);
        assert!(said.contains("trades"), "{said}");
    }
    let header = fs::read_to_string(a.join("entry_lit.ndjson")).unwrap();
    let header: Value = serde_json::from_str(header.lines().next().unwrap()).unwrap();
    assert_eq!(header["format"], "entry_lit/v1");
    assert_eq!(header["threshold"], 1.0);
    let said = env.qrp(&["cross-check-diff", a.to_str().unwrap(), b.to_str().unwrap()]);
    let summary: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(summary["entry_lit"]["only_engine"], 0, "{said}");
    assert_eq!(summary["trades"]["different"], 0, "{said}");
    assert_eq!(
        summary["entry_lit"]["checker"],
        summary["entry_lit"]["engine"]
    );
    // Emitting into a used directory is refused.
    let output = Command::new(env!("CARGO_BIN_EXE_quantsdig"))
        .args([
            "cross-check-emit",
            "--runspec",
            file.to_str().unwrap(),
            "--out",
            a.to_str().unwrap(),
        ])
        .env("QRP_HOME", env.dir.path().join("home"))
        .output()
        .unwrap();
    assert!(!output.status.success());
}

#[test]
fn a_strategy_with_an_operation_the_batch_advances_is_not_deleted_until_it_is_stopped() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let mut create = operation_body(&env, &sessions);
    create["human_confirmed"] = json!(true);
    create["name"] = json!("検証用");
    let created = env.ok("POST", "/api/operations", Some(create));
    let strategy = created["strategy_id"].as_str().unwrap().to_owned();
    let path = format!("/api/strategies/{strategy}/delete");
    let confirm = json!({"human_confirmed": true});

    let refused = env.refused("POST", &path, confirm.clone(), 409, "STRATEGY_IN_USE");
    assert_eq!(
        refused["operations"],
        json!([{"operation_id": "o1", "name": "検証用", "account_kind": "virtual",
                "batch_enabled": true}])
    );
    // Nothing was deleted.
    assert_eq!(
        env.ok("GET", "/api/strategies", None)["strategies"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // Stopped, it no longer holds the Strategy; the operation stays readable.
    env.ok("POST", "/api/operations/o1/stop", Some(confirm.clone()));
    env.ok("POST", &path, Some(confirm));
    assert_eq!(
        env.ok("GET", "/api/strategies", None)["strategies"],
        json!([])
    );
    let detail = env.ok("GET", "/api/operations/o1", None);
    assert_eq!(detail["state"], "STOPPED");
    assert_eq!(detail["strategy_name"], "RSI");
}

#[test]
fn a_data_plane_of_an_older_format_is_told_to_the_person_and_not_as_a_failure_of_the_service() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let mut create = operation_body(&env, &sessions);
    create["human_confirmed"] = json!(true);
    let preview = json!({
        "strategy_id": create["strategy_id"], "version": create["version"],
        "parameters": {"p": 14}, "from": sessions[20].to_string(),
        "to": sessions[sessions.len() - 1].to_string(),
        "initial_cash": "1000000", "commission_rate": 0.0, "slippage_bps": 10.0,
        "target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1,
        "budget_follows_cash": false,
    });
    // The view as the previous build wrote it: no `format`.
    let views = env.data_root().join("data-plane/views");
    for entry in std::fs::read_dir(&views).unwrap() {
        let path = entry.unwrap().path();
        let mut json: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        json.as_object_mut().unwrap().remove("format");
        std::fs::write(&path, json.to_string()).unwrap();
    }

    // A request that opens the view: 409 with the way out, not 500 INTERNAL.
    let refused = env.refused(
        "POST",
        "/api/operations",
        create,
        409,
        "DATA_PLANE_FORMAT_OUTDATED",
    );
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("/setup")
    );
    // So does the Preview.
    let (status, _, text) = env.raw("POST", "/api/strategies/preview", Some(preview));
    let body: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (status, body["error"]["code"].as_str()),
        (409, Some("DATA_PLANE_FORMAT_OUTDATED")),
        "{text}"
    );
    // The data settings screen, where it is set up again, still opens.
    let setup = env.ok("GET", "/api/setup", None);
    assert_eq!(setup["data_plane_format_outdated"], true);
    assert_eq!(setup["jquants"]["coverage"], Value::Null);
}

/// The screen's button moves a view of format 7 (what v2026.11.23.1 wrote) to the current one
/// with no source asked; an older format is sent to the fetch or the command.
#[test]
fn the_screen_moves_a_data_plane_of_the_previous_format_without_asking_a_source() {
    let set_format = |env: &Env, format: Option<u64>| {
        let views = env.data_root().join("data-plane/views");
        for entry in std::fs::read_dir(&views).unwrap() {
            let path = entry.unwrap().path();
            let mut json: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            match format {
                Some(f) => json["format"] = json!(f),
                None => {
                    json.as_object_mut().unwrap().remove("format");
                }
            }
            std::fs::write(&path, json.to_string()).unwrap();
        }
    };
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    // Nothing to move: answered as such.
    let same = env.ok(
        "POST",
        "/api/setup/upgrade",
        Some(json!({"human_confirmed": true})),
    );
    assert_eq!(same["upgraded"], false);

    set_format(&env, Some(7));
    assert_eq!(
        env.ok("GET", "/api/setup", None)["data_plane_format_outdated"],
        true
    );
    env.refused(
        "POST",
        "/api/setup/upgrade",
        json!({}),
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
    );
    let moved = env.ok(
        "POST",
        "/api/setup/upgrade",
        Some(json!({"human_confirmed": true})),
    );
    assert_eq!(moved["upgraded"], true, "{moved}");
    let setup = env.ok("GET", "/api/setup", None);
    assert_eq!(setup["data_plane_format_outdated"], false);
    assert_eq!(
        setup["jquants"]["coverage"]["last"],
        json!(sessions[sessions.len() - 1].to_string())
    );

    // A view from before `format` was written needs J-Quants day by day: not here.
    set_format(&env, None);
    env.refused(
        "POST",
        "/api/setup/upgrade",
        json!({"human_confirmed": true}),
        409,
        "DATA_PLANE_UPGRADE_ASKS_SOURCES",
    );
}

/// The terms of the Exit that a held position was decided by are told with the variable they
/// are (its name and `@comment`) when the reader names the script; storage holds the texts only.
#[test]
fn the_exit_terms_of_a_held_position_carry_the_variable_name_and_comment() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let script = "import primary jquants.equity.daily as s\n\
        @comment \"3日持ったら売る\"\n\
        held3 = position.bars_held >= 3\n\
        crash = pct_change(s.close, 1) < -0.5\n\
        entry(s.close > 0)\n\
        exit_held(held3, crash, s.close < 1)\n";
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let (from, to) = (
        sessions[20].to_string(),
        sessions[sessions.len() - 1].to_string(),
    );
    let definition = json!({"script": script});
    let events = env.preview(json!({
        "definition": definition, "parameters": {}, "from": from, "to": to,
        "initial_cash": "1000000", "commission_rate": 0.001, "slippage_bps": 5,
    }));
    let complete = events.last().unwrap();
    assert_eq!(complete["event"], "complete", "{complete}");
    let preview_id = events[0]["preview_id"].as_str().unwrap().to_owned();

    // The first decision row that read the held position.
    let held_row = |body: Value| -> Value {
        let first = env.ok(
            "POST",
            "/api/strategies/preview/details",
            Some(body.clone()),
        );
        let pages = first["total"].as_u64().unwrap().div_ceil(50);
        for page in 0..pages {
            let mut asked = body.clone();
            asked["page"] = json!(page);
            let got = env.ok("POST", "/api/strategies/preview/details", Some(asked));
            if let Some(row) = got["rows"].as_array().unwrap().iter().find(|r| {
                r["position"]["exit_terms"]
                    .as_array()
                    .is_some_and(|t| !t.is_empty())
            }) {
                return row.clone();
            }
        }
        panic!("no decision read the held position");
    };
    let asked = json!({"preview_id": preview_id, "kind": "decisions"});
    // Without the script the terms are the texts, as stored.
    let bare = held_row(asked.clone());
    let terms = bare["position"]["exit_terms"].as_array().unwrap();
    assert_eq!(terms.len(), 3, "{bare}");
    assert_eq!(terms[0]["text"], "position.bars_held >= 3");
    assert!(terms.iter().all(|t| t.get("name").is_none()));
    // With it, a bare variable is named and carries its comment; the others stay as they are.
    let mut named = asked.clone();
    named["definition"] = definition.clone();
    let row = held_row(named);
    let terms = row["position"]["exit_terms"].as_array().unwrap();
    assert_eq!(terms[0]["name"], "held3", "{row}");
    assert_eq!(terms[0]["comment"], "3日持ったら売る");
    assert_eq!(terms[0]["call"], "exit_held");
    assert_eq!(terms[0]["index"], 0);
    assert_eq!(terms[1]["name"], "crash");
    assert!(terms[1].get("comment").is_none());
    assert_eq!(terms[2]["text"], "s.close < 1");
    assert!(terms[2].get("name").is_none());
    assert_eq!(terms[2]["index"], 2);
    // Another script's texts give no name (never a wrong one).
    let mut other = asked;
    other["definition"] = json!({"script": script.replace("crash = ", "crash2 = ").replace("held3", "held4").replace("exit_held(held4, crash,", "exit_held(held4, crash2,").replace(">= 3", ">= 4")});
    let row = held_row(other);
    assert!(
        row["position"]["exit_terms"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t.get("name").is_none()),
        "{row}"
    );
    // The instrument's own decisions are told the same way.
    let instrument = row["instrument_id"].as_str().unwrap().to_owned();
    let told = env.ok(
        "POST",
        "/api/strategies/preview/instrument",
        Some(json!({"preview_id": preview_id, "instrument_id": instrument, "definition": definition})),
    );
    let named_term = told["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|d| {
            d["position"]["exit_terms"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .find(|t| t["name"] == "held3");
    assert!(named_term.is_some(), "{told}");

    // QQL `trade_list.exit_terms` stay the texts; `exit_term_sources` tells each one's source
    // beside them, in the answer only.
    let listed = env.ok(
        "POST",
        "/api/qql/run",
        Some(json!({"query": {
            "kind": "instruments",
            "strategy": {"definition": definition},
            "period": {"from": from, "to": to},
            "commission_rate": 0.0,
            "slippage_bps": 0.0,
            "trade_list": {"limit": 10000, "exit_terms": true},
        }})),
    );
    let texts = listed["trade_list"]["exit_terms"].as_array().unwrap();
    assert_eq!(texts.len(), 3, "{listed}");
    let sources = listed["trade_list"]["exit_term_sources"]
        .as_array()
        .unwrap();
    assert_eq!(sources.len(), 3);
    assert_eq!(sources[0]["name"], "held3");
    assert_eq!(sources[0]["comment"], "3日持ったら売る");
    assert_eq!(sources[0]["call"], "exit_held");
    assert_eq!(sources[1]["name"], "crash");
    assert!(sources[2].get("name").is_none());
    assert_eq!(sources[2]["index"], 2);
}

#[test]
fn a_comment_before_a_parameter_is_told_with_the_parameter() {
    let env = Env::start();
    let script = "@comment \"何日の高値か\"\n$w: 5\n$k: 2\nimport primary jquants.equity.daily as s\nentry(s.close > rolling_max(s.close, $w) * $k)\nexit(s.close < 1)\n";
    let analysis = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": script})),
    );
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert_eq!(analysis["parameters"][0]["name"], "w");
    assert_eq!(analysis["parameters"][0]["comment"], "何日の高値か");
    assert!(analysis["parameters"][1].get("comment").is_none());
}

/// `instruments` with `sample` as a stream (qql.md 2.8): the start, a line where the
/// points begin with what they evaluate, a line a point with how many are done and the time
/// left by the pace so far, and the answer of the run without `stream`.
#[test]
fn a_sample_of_instruments_is_streamed_a_line_a_point() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let script = "$w: 5\nimport primary jquants.equity.daily as s\nentry(s.close >= rolling_max(s.close, $w))\nexit(s.close < rolling_min(s.close, $w))\n";
    let query = json!({
        "kind": "instruments",
        "strategy": {"definition": {"script": script}},
        "period": {"from": sessions[20].to_string(), "to": sessions[sessions.len() - 1].to_string()},
        "commission_rate": 0.0,
        "slippage_bps": 0.0,
        "expected": true,
        "sample": {"names": [{"name": "w", "from": 2, "to": 12, "whole": true}], "runs": 5},
    });
    let whole = env.ok("POST", "/api/qql/run", Some(json!({"query": query})));
    let points = whole["sample"]["points"].as_array().unwrap();
    let (status, kind, text) = env.raw(
        "POST",
        "/api/qql/run",
        Some(json!({"query": query, "stream": true})),
    );
    assert_eq!(status, 200, "{text}");
    assert!(kind.contains("ndjson"), "{kind}");
    let lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines[0]["type"], "start");
    assert_eq!(lines[0]["total_runs"], points.len());
    assert_eq!(lines[0]["max_runs"], points.len());
    assert!(lines[0]["job"].is_u64());
    let stage = &lines[1];
    assert_eq!(stage["type"], "stage", "{stage}");
    assert_eq!(stage["stage"], 0);
    assert_eq!(stage["points"], points.len());
    assert_eq!(stage["planned_runs"], points.len());
    assert_eq!(stage["sessions"], sessions.len() - 20);
    assert_eq!(
        stage["evaluations"].as_u64().unwrap(),
        points.len() as u64 * stage["instruments"].as_u64().unwrap() * (sessions.len() as u64 - 20)
    );
    let told = &lines[2..lines.len() - 1];
    assert_eq!(told.len(), points.len());
    for (at, line) in told.iter().enumerate() {
        assert_eq!(line["type"], "point", "{line}");
        assert_eq!(line["done"], at + 1);
        assert_eq!(line["planned_runs"], points.len());
        assert!(line["running_ms"].is_u64() && line["remaining_ms"].is_u64());
        // The point is the answer's of that name (in the answer without `stage`).
        let mut point = line["point"].clone();
        assert_eq!(
            point.as_object_mut().unwrap().remove("stage"),
            Some(json!(0))
        );
        let same = points.iter().find(|p| p["name"] == point["name"]).unwrap();
        assert_eq!(point, *same);
        assert!(point["instruments"]["gains"]["sum"].is_number(), "{point}");
    }
    assert_eq!(told.last().unwrap()["remaining_ms"], 0);
    let done = lines.last().unwrap();
    assert_eq!(done["type"], "done", "{done}");
    assert_eq!(done["result"]["sample"], whole["sample"]);
    assert_eq!(done["result"]["result_digest"], whole["result_digest"]);
    // Both runs are in the history; no job is left listed.
    assert_eq!(env.ok("GET", "/api/qql/jobs", None)["jobs"], json!([]));
    // With stages of `narrow`: while it goes, the job listed counts the points planned (as
    // the stream's `planned_runs`), so the points done never pass its `total_runs`.
    let mut staged = query.clone();
    staged["sample"]["runs"] = json!(8);
    staged["narrow"] = json!({"by": "mean_return_difference", "min_trades": 0, "stages": 2,
        "runs": 4});
    std::thread::scope(|scope| {
        let going = scope.spawn(|| {
            let (status, _, text) = env.raw(
                "POST",
                "/api/qql/run",
                Some(json!({"query": staged, "stream": true})),
            );
            assert_eq!(status, 200, "{text}");
            text.lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .collect::<Vec<_>>()
        });
        while !going.is_finished() {
            for job in env.ok("GET", "/api/qql/jobs", None)["jobs"]
                .as_array()
                .unwrap()
            {
                assert_eq!(job["kind"], "instruments");
                assert!(job["done"].as_u64() <= job["total_runs"].as_u64(), "{job}");
                assert!(job["total_runs"].as_u64().unwrap() <= 16, "{job}");
            }
        }
        let lines = going.join().unwrap();
        assert_eq!(lines[0]["max_runs"], 16);
        assert_eq!(lines.last().unwrap()["type"], "done", "{lines:?}");
        for line in lines.iter().filter(|line| line["type"] == "point") {
            assert!(
                line["done"].as_u64() <= line["planned_runs"].as_u64(),
                "{line}"
            );
        }
    });
    // Refused as without `stream`; an `instruments` without `sample` does not take it.
    let mut bad = query.clone();
    bad["sample"]["runs"] = json!(0);
    let mut plain = query.clone();
    plain.as_object_mut().unwrap().remove("sample");
    for body in [
        json!({"query": bad, "stream": true}),
        json!({"query": plain, "stream": true}),
    ] {
        env.refused("POST", "/api/qql/run", body, 400, "QQL_INVALID_QUERY");
    }
}

/// A saved Strategy that names no pair is run on a crypto asset as on a pair: the rules are the
/// script's, and what the run assumes of the asset (the spread, the carry of a day) is the
/// query's. The trades are those of the same rules written in the query. Synthetic values only.
#[test]
fn a_strategy_that_names_no_pair_is_tried_on_a_crypto_asset() {
    let env = Env::start();
    ingest(&env.data_root());
    // Rising one-minute bars from 2024-03-18 09:00 in Japan, six hours of them.
    let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
    let bars: Vec<qrp_data::CryptoBar> = (0..360)
        .map(|m| qrp_data::CryptoBar {
            open_time: first + m * qrp_data::FX_MINUTE_MICROS,
            prices: [10_000_000.0 + m as f64 * 100.0; 4],
            volume: 0.5,
        })
        .collect();
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    more.add_crypto_bars("BTC_JPY", &bars).unwrap();
    more.publish().unwrap();
    let pairless = FX_SCRIPT.replace("asset = gmo.fx.usdjpy.m1, ", "");
    let saved = env.ok(
        "POST",
        "/api/strategies",
        Some(json!({"name": "どれでも", "script": pairless, "human_confirmed": true})),
    );
    let id = saved["strategy_id"].as_str().unwrap();
    let run = |change: &dyn Fn(&mut Value)| {
        let mut query = json!({
            "kind": "fx_trial", "strategy": {"id": id},
            "asset": "gmo.crypto.btcjpy.m1", "spread_bps": 2, "carry_bps_per_day": 4,
            "from": "2024-03-18", "to": "2024-03-20", "slippage_bps": 0,
        });
        change(&mut query);
        env.call("POST", "/api/qql/run", Some(json!({"query": query})))
    };
    let (status, tried) = run(&|_| {});
    assert_eq!(status, 200, "{tried}");
    assert!(tried["total_rows"].as_u64().unwrap() > 0, "{tried}");
    // The rules are the script's, run on the asset and with what the query assumes of it; the
    // same rules written out in a query (the canonical form) make the same trades.
    assert_eq!(tried["query"]["asset"], "gmo.crypto.btcjpy.m1");
    assert_eq!(tried["query"]["frame"], "m15");
    let mut written = tried["query"].clone();
    written.as_object_mut().unwrap().remove("strategy");
    let (status, again) = env.call("POST", "/api/qql/run", Some(json!({"query": written})));
    assert_eq!(status, 200, "{again}");
    assert_eq!(tried["total_rows"], again["total_rows"]);
    assert_eq!(tried["summary"], again["summary"]);
    // What the run assumes of the asset is not the Strategy's: without it the run is refused.
    for key in ["spread_bps", "carry_bps_per_day"] {
        let (status, refused) = run(&|query| {
            query.as_object_mut().unwrap().remove(key);
        });
        assert_eq!(status, 400, "{refused}");
        assert_eq!(refused["error"]["code"], "QQL_INVALID_QUERY", "{refused}");
    }
    // A Strategy that names a pair is that pair's.
    let named = env.ok(
        "POST",
        "/api/strategies",
        Some(json!({"name": "ドル円", "script": FX_SCRIPT, "human_confirmed": true})),
    );
    let (status, refused) = env.call(
        "POST",
        "/api/qql/run",
        Some(json!({"query": {
            "kind": "fx_trial", "strategy": {"id": named["strategy_id"]},
            "asset": "gmo.crypto.btcjpy.m1", "spread_bps": 2, "carry_bps_per_day": 4,
            "from": "2024-03-18", "to": "2024-03-20", "slippage_bps": 0,
        }})),
    );
    assert_eq!(status, 400, "{refused}");
}

#[test]
fn a_rate_of_the_pairs_currencies_reads_the_pair_the_strategy_is_run_on() {
    let env = Env::start();
    ingest(&env.data_root());
    // Two pairs over the same six hours: USD/JPY rises, EUR/JPY falls.
    let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
    let bars = |from: f64, step: f64| -> Vec<qrp_data::FxBar> {
        (0..360)
            .map(|m| {
                let level = from + m as f64 * step;
                qrp_data::FxBar {
                    open_time: first + m * qrp_data::FX_MINUTE_MICROS,
                    bid: [level; 4],
                    ask: [level + 0.002; 4],
                }
            })
            .collect()
    };
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    more.add_fx_bars("USD_JPY", &bars(150.0, 0.001)).unwrap();
    more.add_fx_bars("EUR_JPY", &bars(160.0, -0.001)).unwrap();
    more.publish().unwrap();
    let save = |name: &str, script: &str| {
        let saved = env.ok(
            "POST",
            "/api/strategies",
            Some(json!({"name": name, "script": script, "human_confirmed": true})),
        );
        saved["strategy_id"].as_str().unwrap().to_owned()
    };
    // The base currency against the yen, without naming the pair; the same rule written
    // with the pair's own bars.
    let rules =
        |rate: &str| format!("up = {rate} > lag({rate}, 1)\nentry(up, m.hour >= 9)\nmax_bars(3)");
    let shared = save(
        "基軸の上げ",
        &format!("market(fx, frame = m15)\n{}", rules("rate(base, jpy)")),
    );
    let own = save(
        "USD/JPYの上げ",
        &format!(
            "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\n{}",
            rules("m.close")
        ),
    );
    let trial = |id: &str, asset: &str| {
        env.call(
            "POST",
            "/api/qql/run",
            Some(json!({"query": {
                "kind": "fx_trial", "strategy": {"id": id}, "asset": asset,
                "from": "2024-03-18", "to": "2024-03-20", "slippage_bps": 0,
            }})),
        )
    };
    let (status, usd) = trial(&shared, "gmo.fx.usdjpy.m1");
    assert_eq!(status, 200, "{usd}");
    let (_, written) = trial(&own, "gmo.fx.usdjpy.m1");
    assert!(usd["total_rows"].as_u64().unwrap() >= 4, "{usd}");
    assert_eq!(usd["rows"], written["rows"]);
    assert_eq!(usd["summary"], written["summary"]);
    // On the falling pair the same Strategy reads that pair, and never enters.
    let (status, eur) = trial(&shared, "gmo.fx.eurjpy.m1");
    assert_eq!(status, 200, "{eur}");
    assert_eq!(eur["total_rows"], 0, "{eur}");
    // The run keeps the rule as the close it stood for, and is read again from its history.
    let run_id = usd["run_id"].as_str().unwrap();
    let again = env.ok("GET", &format!("/api/qql/runs/{run_id}"), None);
    assert_eq!(again["query"]["let"]["up"], "m.close > lag(m.close, 1)");
    assert_eq!(again["result_digest"], usd["result_digest"]);
    let day = env.ok(
        "GET",
        &format!("/api/qql/runs/{run_id}/fx_day/2024-03-18"),
        None,
    );
    assert_eq!(
        day["trades"].as_array().unwrap().len() as u64,
        usd["total_rows"].as_u64().unwrap()
    );
    // On both pairs at once. `rate(usd, jpy)` is the pair's own close on USD/JPY and another
    // pair's on EUR/JPY: the query kept is not one pair's writing-out of the rule, and read
    // again from its history it gives the same.
    let dollar = save(
        "ドル円の上げ",
        &format!("market(fx, frame = m15)\n{}", rules("rate(usd, jpy)")),
    );
    let pairs = |rules: Value| {
        let mut query = json!({
            "kind": "fx_trial_pairs",
            "assets": ["gmo.fx.usdjpy.m1", "gmo.fx.eurjpy.m1"],
            "from": "2024-03-18", "to": "2024-03-20", "slippage_bps": 0,
        });
        for (key, value) in rules.as_object().unwrap() {
            query[key] = value.clone();
        }
        env.ok("POST", "/api/qql/run", Some(json!({"query": query})))
    };
    for rules in [
        json!({"strategy": {"id": dollar}}),
        json!({
            "frame": "m15",
            "let": {"up": "rate(usd, jpy) > lag(rate(usd, jpy), 1)"},
            "long": {"entry": "(up) & (m.hour >= 9)", "max_bars": 3},
        }),
    ] {
        let both = pairs(rules.clone());
        assert_eq!(both["pairs"][0]["pair"], "USD_JPY", "{both}");
        assert_eq!(both["pairs"][0]["trades"], usd["total_rows"], "{rules}");
        // EUR/JPY enters by the dollar's rise too, at its own prices.
        assert_eq!(both["pairs"][1]["trades"], usd["total_rows"], "{rules}");
        let kept = env.ok(
            "GET",
            &format!("/api/qql/runs/{}", both["run_id"].as_str().unwrap()),
            None,
        );
        assert!(
            !kept["query"].to_string().contains(".close"),
            "one pair's writing-out was kept: {}",
            kept["query"]
        );
        let again = env.ok(
            "POST",
            "/api/qql/run",
            Some(json!({"query": kept["query"]})),
        );
        assert_eq!(again["query_id"], both["query_id"], "{rules}");
        assert_eq!(again["result_digest"], both["result_digest"], "{rules}");
    }
    // A rule every pair writes out the same (`rate(base, jpy)` on two yen pairs) is kept so.
    let same = pairs(json!({"strategy": {"id": shared}}));
    assert_eq!(same["pairs"][1]["trades"], 0, "{same}");

    // A rate no pair gives: the script is saved (some pair gives it), and the pair that
    // lacks it says so when run.
    let lacking = save(
        "相手とドル",
        "market(fx, frame = m15)\nentry(rate(quote, usd) > 0)\nmax_bars(3)",
    );
    let (status, refused) = trial(&lacking, "gmo.fx.usdjpy.m1");
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["error"]["code"], "FX_RATE_NO_PAIR");
    // One no pair gives at all is refused when saved.
    env.refused(
        "POST",
        "/api/strategies",
        json!({"name": "無い", "script": "market(fx, frame = m15)\nentry(rate(jpy, base) > 0)\nmax_bars(3)", "human_confirmed": true}),
        400,
        "FX_RATE_NO_PAIR",
    );
}

/// One-minute bars that wander (no random numbers: two waves), `n` of them from 2024-03-18
/// 09:00 in Japan.
fn wandering_fx_bars(n: i64) -> Vec<qrp_data::FxBar> {
    let first = 19_800 * 1440 * qrp_data::FX_MINUTE_MICROS;
    let level = |m: i64| {
        let m = m as f64;
        150.0 + (m / 37.0).sin() * 0.4 + (m / 211.0).sin() * 1.1
    };
    (0..n)
        .map(|m| {
            let (open, close) = (level(m), level(m + 1));
            let bid = [
                open,
                open.max(close) + 0.003,
                open.min(close) - 0.003,
                close,
            ];
            qrp_data::FxBar {
                open_time: first + m * qrp_data::FX_MINUTE_MICROS,
                bid,
                ask: bid.map(|v| v + 0.002),
            }
        })
        .collect()
}

fn vary_query(fast: &[u32], slow: &[u32]) -> Value {
    json!({
        "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "m1",
        "from": "2024-03-18", "to": "2024-03-22", "slippage_bps": 0,
        "let": {
            "fast": "ema(m.close, n, start=first)", "slow": "ema(m.close, k, start=first)",
        },
        "long": {"entry": "fast > slow", "exit": "fast < slow", "stop_loss": 0.002},
        "short": {"entry": "fast < slow", "exit": "fast > slow", "stop_loss": 0.002},
        "vary": [{"name": "n", "values": fast}, {"name": "k", "values": slow}],
    })
}

/// `hours` of a trial: entries only inside the hours written beside the rules, and what is
/// held closed at the time of day; the same in each run of `fx_trial_vary` and each pair of
/// `fx_trial_pairs`. A query without it says what it said before.
#[test]
fn an_fx_trial_trades_in_the_hours_written_beside_its_rules() {
    let env = Env::start();
    ingest(&env.data_root());
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    // From 09:00 of a Monday to 10:00 of the next day.
    more.add_fx_bars("USD_JPY", &wandering_fx_bars(1_500))
        .unwrap();
    more.add_fx_bars("EUR_JPY", &wandering_fx_bars(1_500))
        .unwrap();
    more.publish().unwrap();
    let run = |query: Value| env.call("POST", "/api/qql/run", Some(json!({"query": query})));
    let trial = |hours: Value| {
        let mut one = vary_query(&[8], &[40]);
        one["kind"] = json!("fx_trial");
        one.as_object_mut().unwrap().remove("vary");
        one["let"]["fast"] = json!("ema(m.close, 8, start=first)");
        one["let"]["slow"] = json!("ema(m.close, 40, start=first)");
        one["limit"] = json!(1000);
        if !hours.is_null() {
            one["hours"] = hours;
        }
        one
    };
    let hours = json!({"entry_jst": [["10:00", "12:00"], ["22:00", "02:00"]], "flat_jst": "11:30"});
    let (status, timed) = run(trial(hours.clone()));
    assert_eq!(status, 200, "{timed}");
    let (status, plain) = run(trial(Value::Null));
    assert_eq!(status, 200, "{plain}");
    // Without it: no word of it, and another query.
    assert_ne!(timed["query_id"], plain["query_id"]);
    assert!(plain.get("outside_hours").is_none(), "{plain}");
    assert!(plain["summary"]["all"]["reasons"].get("TIME").is_none());
    assert!(
        !plain["trade_days"]["columns"]
            .as_array()
            .unwrap()
            .contains(&json!("time"))
    );
    // With it: every entry is at an open inside the hours, and nothing is held over 11:30.
    assert!(timed["outside_hours"].as_u64().unwrap() > 0, "{timed}");
    assert_eq!(
        timed["trade_days"]["columns"].as_array().unwrap().last(),
        Some(&json!("time"))
    );
    let columns = timed["columns"].as_array().unwrap();
    let at = |name: &str| columns.iter().position(|c| c == name).unwrap();
    let rows = timed["rows"].as_array().unwrap();
    assert!(rows.len() > 2, "{timed}");
    let minute = |text: &str| {
        let time = text.split_once('T').unwrap().1;
        time[0..2].parse::<u32>().unwrap() * 60 + time[3..5].parse::<u32>().unwrap()
    };
    let mut by_time = 0;
    for row in rows {
        let (entered, left) = (
            row[at("entry_time")].as_str().unwrap(),
            row[at("exit_time")].as_str().unwrap(),
        );
        let m = minute(entered);
        assert!(
            (600..720).contains(&m) || !(120..1320).contains(&m),
            "entered at {entered}"
        );
        if row[at("reason")] == "TIME" {
            by_time += 1;
            assert_eq!(minute(left), 690, "left at {left}");
        }
        // 11:30 of the entry's day (or of the next, for an entry after it) is not passed.
        let (day_in, day_out) = (&entered[..10], &left[..10]);
        assert!(
            (day_in == day_out && (m >= 690 || minute(left) <= 690))
                || (day_in != day_out && m >= 690 && minute(left) <= 690),
            "{entered} to {left}"
        );
    }
    assert_eq!(timed["summary"]["all"]["reasons"]["TIME"], by_time);
    assert!(by_time > 0, "{timed}");
    // The run of a sweep with the same hours is that trial.
    let mut swept = vary_query(&[5, 8], &[40, 60]);
    swept["hours"] = hours.clone();
    let (status, swept) = run(swept);
    assert_eq!(status, 200, "{swept}");
    assert_eq!(swept["query"]["hours"], hours, "{swept}");
    let all = &timed["summary"]["all"];
    for (n, key) in ["trades", "wins", "losses", "win_rate", "sum_return"]
        .iter()
        .enumerate()
    {
        assert_eq!(swept["runs"]["rows"][2][2 + n], all[*key], "{key}");
    }
    // Pairs: a pair with hours of its own is tried with them, the others with the query's.
    let pairs = |change: Value| {
        let mut query = trial(hours.clone());
        query["kind"] = json!("fx_trial_pairs");
        query.as_object_mut().unwrap().remove("asset");
        query.as_object_mut().unwrap().remove("limit");
        query["assets"] = json!(["gmo.fx.usdjpy.m1", "gmo.fx.eurjpy.m1"]);
        for (key, value) in change.as_object().unwrap() {
            query[key] = value.clone();
        }
        run(query)
    };
    let (status, same) = pairs(json!({}));
    assert_eq!(status, 200, "{same}");
    let narrow = json!({"entry_jst": [["10:00", "10:30"]]});
    let (status, apart) = pairs(json!({"hours_by_asset": {"gmo.fx.eurjpy.m1": narrow}}));
    assert_eq!(status, 200, "{apart}");
    assert_eq!(apart["query"]["hours"], hours, "{apart}");
    assert_eq!(apart["query"]["hours_by_asset"]["gmo.fx.eurjpy.m1"], narrow);
    let of = |result: &Value, pair: &str| {
        result["pairs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["pair"] == pair)
            .unwrap_or_else(|| panic!("{pair} in {result}"))["summary"]["all"]
            .clone()
    };
    assert_eq!(of(&apart, "USD_JPY"), of(&same, "USD_JPY"));
    assert_eq!(of(&same, "USD_JPY")["trades"], all["trades"]);
    assert_ne!(
        of(&apart, "EUR_JPY")["trades"],
        of(&same, "EUR_JPY")["trades"]
    );
    let (status, refused) = pairs(json!({"hours_by_asset": {"gmo.fx.gbpjpy.m1": narrow}}));
    assert_eq!(status, 400, "{refused}");
    // A wrong shape is refused.
    let (status, refused) = run(trial(json!({"entry_jst": [["10:00"]]})));
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["error"]["code"], "QQL_INVALID_QUERY");
}

/// The row of `n` and `k` of a result of [`vary_query`], with 0.002 (the width
/// `vary_query` writes) before it.
fn swept_row(swept: &Value, n: u64, k: u64) -> Value {
    let row = swept["runs"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row[0] == n && row[1] == k)
        .unwrap_or_else(|| panic!("{n} {k} in {swept}"));
    let mut with_width = vec![json!(0.002)];
    with_width.extend(row.as_array().unwrap().iter().cloned());
    Value::Array(with_width)
}

/// `assets` of an `fx_trial_vary`: every run is tried on each asset and its row is what they
/// say together, as returns; the days, `roll` and `chance` are of the runs together. A
/// query of one `asset` says what it said.
#[test]
fn a_varied_fx_trial_of_several_assets_says_each_run_of_them_together() {
    let env = Env::start();
    ingest(&env.data_root());
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    more.add_fx_bars("USD_JPY", &wandering_fx_bars(1_500))
        .unwrap();
    // Another pair: the same waves later and at another level, a day longer.
    let other: Vec<qrp_data::FxBar> = wandering_fx_bars(3_000)
        .into_iter()
        .skip(90)
        .zip(wandering_fx_bars(3_000))
        .map(|(shape, time)| qrp_data::FxBar {
            open_time: time.open_time,
            bid: shape.bid.map(|v| v + 12.0),
            ask: shape.ask.map(|v| v + 12.001),
        })
        .collect();
    more.add_fx_bars("EUR_JPY", &other).unwrap();
    more.publish().unwrap();
    let run = |query: &Value| env.call("POST", "/api/qql/run", Some(json!({"query": query})));
    let (usd, eur) = ("gmo.fx.usdjpy.m1", "gmo.fx.eurjpy.m1");
    let one = |asset: &str, change: &dyn Fn(&mut Value)| {
        let mut query = vary_query(&[5, 8], &[20, 40]);
        query["asset"] = json!(asset);
        query["days"] = json!(true);
        change(&mut query);
        let (status, said) = run(&query);
        assert_eq!(status, 200, "{said}");
        said
    };
    let both = |change: &dyn Fn(&mut Value)| {
        let mut query = vary_query(&[5, 8], &[20, 40]);
        query.as_object_mut().unwrap().remove("asset");
        // The order written is not the order kept.
        query["assets"] = json!([eur, usd]);
        change(&mut query);
        query
    };
    let (status, together) = run(&both(&|q| q["days"] = json!(true)));
    assert_eq!(status, 200, "{together}");
    assert_eq!(together["query"]["assets"], json!([usd, eur]));
    assert!(together["query"].get("asset").is_none(), "{together}");
    assert_eq!(together["assets"], json!([usd, eur]));
    assert!(together.get("pair").is_none() && together.get("pip_size").is_none());
    // As a stream: the rows come when every pair has tried a run, the same rows as the answer;
    // a `tried` line, while none is whole yet, counts the runs tried on any pair.
    let (status, _, text) = env.raw(
        "POST",
        "/api/qql/run",
        Some(json!({"query": both(&|q| q["days"] = json!(true)), "stream": true})),
    );
    assert_eq!(status, 200, "{text}");
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let streamed: Vec<Value> = lines
        .iter()
        .filter(|l| l["type"] == "rows")
        .flat_map(|l| l["rows"].as_array().unwrap().clone())
        .collect();
    assert_eq!(&streamed, together["runs"]["rows"].as_array().unwrap());
    for told in lines.iter().filter(|l| l["type"] == "tried") {
        assert_eq!(told["pairs"], 2, "{told}");
        assert!(told["tried"].as_u64().unwrap() <= 4 * 2, "{told}");
    }
    // `daily`: `day_ratio` after what the pairs say together, from the days of both (the
    // closed returns of `run_days`, the other days of the period 0).
    let (status, daily) = run(&both(&|q| {
        q["days"] = json!(true);
        q["daily"] = json!(true);
    }));
    assert_eq!(status, 200, "{daily}");
    assert_eq!(daily["run_days"], together["run_days"]);
    let (rows, plain) = (
        daily["runs"]["rows"].as_array().unwrap(),
        together["runs"]["rows"].as_array().unwrap(),
    );
    assert_eq!(
        daily["runs"]["columns"].as_array().unwrap().last().unwrap(),
        "day_ratio"
    );
    let mut read = 0;
    for (run, (row, plain)) in rows.iter().zip(plain).enumerate() {
        let said = row.as_array().unwrap();
        assert_eq!(said[..said.len() - 1], plain.as_array().unwrap()[..]);
        let sums: Vec<f64> = daily["run_days"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|day| day[0] == run)
            .map(|day| day[3].as_f64().unwrap())
            .collect();
        if let Some(ratio) = said.last().unwrap().as_f64() {
            read += 1;
            assert_eq!(
                ratio > 0.0,
                sums.iter().sum::<f64>() > 0.0,
                "{run} {sums:?}"
            );
        }
    }
    assert!(read > 0, "{daily}");
    let columns = together["runs"]["columns"].as_array().unwrap();
    assert_eq!(
        *columns,
        json!([
            "n",
            "k",
            "trades",
            "wins",
            "losses",
            "win_rate",
            "sum_return",
            "mean_return",
            "gross_profit",
            "gross_loss",
            "profit_factor",
            "mean_bars",
            "positive_pairs",
            "pairs_traded"
        ])
        .as_array()
        .unwrap()
        .clone()
    );
    let apart = [one(usd, &|_| {}), one(eur, &|_| {})];
    let near = |a: f64, b: f64| (a - b).abs() <= 1e-9 * (1.0 + a.abs().max(b.abs()));
    let rows = together["runs"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    let mut traded_somewhere = 0;
    for (at, row) in rows.iter().enumerate() {
        let of = |said: &Value, name: &str| {
            let columns = said["runs"]["columns"].as_array().unwrap();
            let place = columns.iter().position(|c| c == name).unwrap();
            said["runs"]["rows"][at][place].as_f64().unwrap_or(0.0)
        };
        let sum = |name: &str| apart.iter().map(|said| of(said, name)).sum::<f64>();
        assert_eq!(row[0], apart[0]["runs"]["rows"][at][0]);
        assert_eq!(row[1], apart[0]["runs"]["rows"][at][1]);
        let trades = sum("trades");
        traded_somewhere += u64::from(trades > 0.0);
        for name in ["trades", "wins", "losses"] {
            assert_eq!(of(&together, name), sum(name), "{name} of run {at}");
        }
        for name in ["sum_return", "gross_profit", "gross_loss"] {
            assert!(near(of(&together, name), sum(name)), "{name} of run {at}");
        }
        assert!(near(
            of(&together, "mean_return") * trades,
            sum("sum_return")
        ));
        assert!(near(of(&together, "win_rate") * trades, sum("wins")));
        if sum("gross_loss") > 0.0 {
            assert!(near(
                of(&together, "profit_factor") * sum("gross_loss"),
                sum("gross_profit")
            ));
        } else {
            let place = columns.iter().position(|c| c == "profit_factor").unwrap();
            assert!(row[place].is_null(), "{row}");
        }
        let bars: f64 = apart
            .iter()
            .map(|said| of(said, "mean_bars") * of(said, "trades"))
            .sum();
        assert!(near(of(&together, "mean_bars") * trades, bars));
        let count = |pass: &dyn Fn(&Value) -> bool| apart.iter().filter(|s| pass(s)).count();
        assert_eq!(
            of(&together, "positive_pairs"),
            count(&|said| of(said, "sum_return") > 0.0) as f64
        );
        assert_eq!(
            of(&together, "pairs_traded"),
            count(&|said| of(said, "trades") > 0.0) as f64
        );
        // The days of the run: those of either asset, a day of both their sum.
        let mut days: std::collections::BTreeMap<String, Vec<f64>> = Default::default();
        for said in &apart {
            for day in said["run_days"]["rows"].as_array().unwrap() {
                if day[0] != at {
                    continue;
                }
                let figures: Vec<f64> = (2..10).map(|i| day[i].as_f64().unwrap()).collect();
                let sums = days
                    .entry(day[1].as_str().unwrap().to_owned())
                    .or_insert_with(|| vec![0.0; 8]);
                for (sum, figure) in sums.iter_mut().zip(figures) {
                    *sum += figure;
                }
            }
        }
        let said: Vec<&Value> = together["run_days"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|day| day[0] == at)
            .collect();
        assert_eq!(said.len(), days.len(), "run {at}");
        for (day, (date, sums)) in said.iter().zip(&days) {
            assert_eq!(day[1], date.as_str());
            for (i, sum) in sums.iter().enumerate() {
                assert!(near(day[2 + i].as_f64().unwrap(), *sum), "{date} {i}");
            }
        }
    }
    assert!(traded_somewhere >= 3, "{together}");
    assert!(
        rows.iter().any(|row| row[13] == 2),
        "both assets trade in some run: {together}"
    );

    // The hours of one asset of its own: that asset's runs are those of the hours.
    let narrow = json!({"entry_jst": [["10:00", "12:00"]]});
    let (status, timed) = run(&both(&|q| {
        q["hours_by_asset"] = json!({eur: narrow});
    }));
    assert_eq!(status, 200, "{timed}");
    assert_eq!(timed["query"]["hours_by_asset"][eur], narrow);
    assert!(timed["query"].get("hours").is_none(), "{timed}");
    let eur_timed = one(eur, &|q| q["hours"] = narrow.clone());
    for at in 0..4 {
        let trades = |said: &Value| said["runs"]["rows"][at][2].as_u64().unwrap();
        assert_eq!(
            trades(&timed),
            trades(&eur_timed) + trades(&apart[0]),
            "run {at}"
        );
    }
    assert_ne!(timed["runs"]["rows"], together["runs"]["rows"]);

    // One asset written as `assets`: `roll` and `chance` by the return are those of the
    // query of that `asset`.
    let rolled = |change: &dyn Fn(&mut Value)| {
        let mut query = vary_query(&[5, 8], &[20, 40]);
        query["roll"] = json!({"learn": 1, "apply": 1, "min_trades": 0});
        query["chance"] = json!({"draws": 100});
        change(&mut query);
        run(&query)
    };
    let (status, alone) = rolled(&|q| {
        q["roll"]["by"] = json!("sum_return");
        q["chance"]["by"] = json!("sum_return");
    });
    assert_eq!(status, 200, "{alone}");
    let (status, listed) = rolled(&|q| {
        q.as_object_mut().unwrap().remove("asset");
        q["assets"] = json!([usd]);
    });
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["query"]["roll"]["by"], "sum_return");
    assert_eq!(listed["query"]["chance"]["by"], "sum_return");
    assert_eq!(listed["roll"], alone["roll"]);
    assert_eq!(listed["chance"]["levels"], alone["chance"]["levels"]);
    // Of both assets: over the days either has a bar on (the longer one's).
    let (status, rolled_both) = rolled(&|q| {
        q.as_object_mut().unwrap().remove("asset");
        q["assets"] = json!([usd, eur]);
    });
    assert_eq!(status, 200, "{rolled_both}");
    assert!(
        rolled_both["roll"]["steps"]["rows"]
            .as_array()
            .unwrap()
            .len()
            > listed["roll"]["steps"]["rows"].as_array().unwrap().len(),
        "{rolled_both}"
    );

    // `refine` goes around the points of the rows together.
    let (status, refined) = run(&both(&|q| {
        q["refine"] = json!({"by": "positive_pairs", "stages": 1, "around": 1, "min_trades": 0});
    }));
    assert_eq!(status, 200, "{refined}");
    assert!(refined["total_runs"].as_u64().unwrap() > 4, "{refined}");
    assert_eq!(refined["refine"]["by"], "positive_pairs");

    for (wrong, code) in [
        (both(&|q| q["asset"] = json!(usd)), "QQL_INVALID_QUERY"),
        (
            both(&|q| q["roll"] = json!({"learn": 1, "apply": 1, "by": "sum_pips"})),
            "QQL_INVALID_QUERY",
        ),
        (
            both(&|q| q["chance"] = json!({"by": "sum_pips"})),
            "QQL_INVALID_QUERY",
        ),
        (
            both(&|q| q["refine"] = json!({"by": "sum_pips"})),
            "QQL_INVALID_QUERY",
        ),
        (
            both(&|q| q["hours_by_asset"] = json!({"gmo.fx.gbpjpy.m1": narrow})),
            "QQL_INVALID_QUERY",
        ),
        (
            both(&|q| q["assets"] = json!([usd, usd])),
            "QQL_INVALID_QUERY",
        ),
        (
            both(&|q| q["assets"] = json!([usd, "gmo.fx.nothere.m1"])),
            "FX_ASSET_NOT_FOUND",
        ),
        (
            {
                let mut query = vary_query(&[5, 8], &[20, 40]);
                query["hours_by_asset"] = json!({usd: narrow});
                query
            },
            "QQL_INVALID_QUERY",
        ),
    ] {
        let (status, refused) = run(&wrong);
        assert_eq!(status, 400, "{refused}");
        assert_eq!(refused["error"]["code"], code, "{wrong}");
    }
}

/// A name of `vary` may be the most bars held (`max_bars`) and a time of `hours`, and six
/// names are varied at once: each row is the `fx_trial` with the values written out.
#[test]
fn a_varied_fx_trial_varies_the_bars_held_and_the_hours_and_six_names() {
    let env = Env::start();
    ingest(&env.data_root());
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    more.add_fx_bars("USD_JPY", &wandering_fx_bars(4_000))
        .unwrap();
    more.publish().unwrap();
    let run = |query: &Value| env.call("POST", "/api/qql/run", Some(json!({"query": query})));
    let query = json!({
        "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "m1",
        "from": "2024-03-18", "to": "2024-03-22", "slippage_bps": 0,
        "let": {
            "fast": "ema(m.close, n, start=first)", "slow": "ema(m.close, k, start=first)",
        },
        "long": {"entry": "fast > slow", "exit": "fast < slow", "stop_loss": "w", "max_bars": "held"},
        "short": {"entry": "fast < slow", "exit": "fast > slow", "stop_loss": "w", "max_bars": "held"},
        "hours": {"entry_jst": [["open", "23:00"]], "flat_jst": "flat"},
        "vary": [
            {"name": "n", "values": [5, 8]},
            {"name": "k", "values": [20, 40]},
            {"name": "w", "values": [0.002, 0.004]},
            {"name": "held", "values": [5, 60]},
            {"name": "open", "values": [540, 780]},
            {"name": "flat", "values": [1380, 1410]},
        ],
    });
    let (status, swept) = run(&query);
    assert_eq!(status, 200, "{swept}");
    assert_eq!(swept["total_runs"], 64);
    // The query keeps the names where they were written.
    assert_eq!(swept["query"]["long"]["max_bars"], "held");
    assert_eq!(swept["query"]["hours"], query["hours"]);
    let columns = swept["runs"]["columns"].as_array().unwrap();
    assert_eq!(columns[..6], ["n", "k", "w", "held", "open", "flat"]);
    let rows = swept["runs"]["rows"].as_array().unwrap();
    let trades: std::collections::BTreeSet<u64> =
        rows.iter().map(|row| row[6].as_u64().unwrap()).collect();
    assert!(trades.len() > 4, "the names change the trades: {trades:?}");
    let time = |minutes: u64| format!("{:02}:{:02}", minutes / 60, minutes % 60);
    for at in [0, 21, 42, 63] {
        let row = &rows[at];
        let mut one = query.clone();
        one["kind"] = json!("fx_trial");
        one.as_object_mut().unwrap().remove("vary");
        one["let"]["fast"] = json!(format!("ema(m.close, {}, start=first)", row[0]));
        one["let"]["slow"] = json!(format!("ema(m.close, {}, start=first)", row[1]));
        for side in ["long", "short"] {
            one[side]["stop_loss"] = row[2].clone();
            one[side]["max_bars"] = row[3].clone();
        }
        one["hours"] = json!({
            "entry_jst": [[time(row[4].as_u64().unwrap()), "23:00"]],
            "flat_jst": time(row[5].as_u64().unwrap()),
        });
        let (status, alone) = run(&one);
        assert_eq!(status, 200, "{alone}");
        let all = &alone["summary"]["all"];
        for (place, name) in ["trades", "wins", "losses", "win_rate", "sum_return"]
            .iter()
            .enumerate()
        {
            assert_eq!(row[6 + place], all[*name], "{name} of run {at}");
        }
    }
    // A seventh name, a time that is no minute of the day, and a count with a point.
    let mut seven = query.clone();
    seven["vary"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "z", "values": [1, 2]}));
    let mut late = query.clone();
    late["vary"][5]["values"] = json!([1380, 1440]);
    let mut part = query.clone();
    part["vary"][3]["values"] = json!([5, 7.5]);
    for wrong in [seven, late, part] {
        let (status, refused) = run(&wrong);
        assert_eq!(status, 400, "{refused}");
        assert_eq!(refused["error"]["code"], "QQL_INVALID_QUERY", "{wrong}");
    }
}

/// `sample` of an `fx_trial_vary`: the runs are points spread over the names' ranges, each
/// the `fx_trial` of its values; the same seed gives the same answer.
/// The ledger of tries beside the history: a row per successful run of a counted kind, in the
/// history's order, holding what the counts read and nothing of the query or its result.
fn the_ledger_of_tries_follows_the_history(data_root: &std::path::Path, kinds: &[&str]) -> usize {
    let lines = |name: &str| -> Vec<Value> {
        std::fs::read_to_string(data_root.join("qql").join(name))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    };
    let ran: Vec<Value> = lines("history.jsonl")
        .into_iter()
        .filter(|line| {
            line["outcome"] == "OK"
                && kinds.contains(&line["query"]["kind"].as_str().unwrap())
                && line["named"].as_bool() != Some(false)
        })
        .map(|line| line["run_id"].clone())
        .collect();
    let rows = lines("tried.jsonl");
    let kept: Vec<Value> = rows.iter().map(|row| row["run_id"].clone()).collect();
    assert_eq!(kept, ran);
    for row in &rows {
        for key in ["query", "result", "view", "code", "caller"] {
            assert!(row.get(key).is_none(), "{key} in {row}");
        }
        assert!(row.get("unreadable").is_none(), "{row}");
        match row["kind"].as_str().unwrap() {
            "portfolio" => assert!(row["keys"].as_array().is_some_and(|k| !k.is_empty())),
            "fx_trial_vary" => assert!(row["tried"]["runs"].as_u64().unwrap() > 0, "{row}"),
            _ => assert!(
                row["shape"].is_string() && row["period"].is_array(),
                "{row}"
            ),
        }
    }
    rows.len()
}

#[test]
fn a_varied_fx_trial_runs_points_spread_over_the_ranges_when_asked_for_a_sample() {
    let env = Env::start();
    ingest(&env.data_root());
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    more.add_fx_bars("USD_JPY", &wandering_fx_bars(4_000))
        .unwrap();
    more.publish().unwrap();
    let run = |query: &Value| env.call("POST", "/api/qql/run", Some(json!({"query": query})));
    let asked = |change: &dyn Fn(&mut Value)| {
        let mut query = vary_query(&[5, 8], &[20, 40]);
        query["long"]["stop_loss"] = json!("w");
        query["short"]["stop_loss"] = json!("w");
        query["vary"] = json!([
            {"name": "n", "from": 3, "to": 15, "whole": true},
            {"name": "k", "from": 20, "to": 120, "whole": true, "scale": "log"},
            {"name": "w", "from": 0.001, "to": 0.006},
        ]);
        query["sample"] = json!({"runs": 40});
        change(&mut query);
        query
    };
    let (status, sampled) = run(&asked(&|_| {}));
    assert_eq!(status, 200, "{sampled}");
    assert_eq!(sampled["total_runs"], 40);
    assert_eq!(sampled["query"]["sample"], json!({"runs": 40, "seed": 1}));
    // Nothing of these rules was tried before.
    assert_eq!(
        sampled["tried_before"],
        json!({"queries": 0, "runs": 0, "added_at_most": 0, "lines_unreadable": 0})
    );
    assert_eq!(
        sampled["query"]["vary"][1],
        json!({"name": "k", "from": 20.0, "to": 120.0, "whole": true, "scale": "log"})
    );
    let rows = sampled["runs"]["rows"].as_array().unwrap();
    for row in rows {
        assert!((3..=15).contains(&row[0].as_i64().unwrap()), "{row}");
        assert!((20..=120).contains(&row[1].as_i64().unwrap()), "{row}");
        assert!((0.001..=0.006).contains(&row[2].as_f64().unwrap()), "{row}");
    }
    // Every name moves from run to run.
    for axis in 0..3 {
        let values: std::collections::BTreeSet<String> =
            rows.iter().map(|row| row[axis].to_string()).collect();
        assert!(values.len() > 8, "{values:?}");
    }
    for at in [0, 17, 39] {
        let row = &rows[at];
        let mut one = vary_query(&[5, 8], &[20, 40]);
        one["kind"] = json!("fx_trial");
        one.as_object_mut().unwrap().remove("vary");
        one["let"]["fast"] = json!(format!("ema(m.close, {}, start=first)", row[0]));
        one["let"]["slow"] = json!(format!("ema(m.close, {}, start=first)", row[1]));
        one["long"]["stop_loss"] = row[2].clone();
        one["short"]["stop_loss"] = row[2].clone();
        let (status, alone) = run(&one);
        assert_eq!(status, 200, "{alone}");
        let all = &alone["summary"]["all"];
        for (place, name) in ["trades", "wins", "losses", "win_rate", "sum_return"]
            .iter()
            .enumerate()
        {
            assert_eq!(row[3 + place], all[*name], "{name} of run {at}");
        }
    }
    let (_, again) = run(&asked(&|_| {}));
    assert_eq!(again["runs"], sampled["runs"]);
    let (_, other) = run(&asked(&|q| q["sample"]["seed"] = json!(7)));
    assert_ne!(other["runs"]["rows"], sampled["runs"]["rows"]);
    assert_ne!(other["query_id"], sampled["query_id"]);
    // With `chance`; not with what reads the points beside a point of a grid.
    let (status, drawn) = run(&asked(&|q| q["chance"] = json!({"draws": 100})));
    assert_eq!(status, 200, "{drawn}");
    // `effects`: the runs cut by each name's values, the same runs as without it.
    assert!(sampled.get("effects").is_none());
    // Without a `by` it reads `day_ratio`, which the rows say after what they said (`daily`
    // written false: `mean_return`, and the rows as they were).
    let (status, read) = run(&asked(&|q| q["effects"] = json!({"bins": 3})));
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["query"]["daily"], json!(true));
    assert_eq!(
        read["query"]["effects"],
        json!({"by": "day_ratio", "bins": 3, "parts": 4, "min_trades": 1})
    );
    let width = sampled["runs"]["columns"].as_array().unwrap().len();
    assert_eq!(read["runs"]["columns"][width], json!("day_ratio"));
    for (with, without) in read["runs"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .zip(sampled["runs"]["rows"].as_array().unwrap())
    {
        assert_eq!(
            with.as_array().unwrap()[..width],
            without.as_array().unwrap()[..]
        );
    }
    let (status, read) = run(&asked(&|q| {
        q["effects"] = json!({"bins": 3});
        q["daily"] = json!(false);
    }));
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["runs"], sampled["runs"]);
    assert_eq!(
        read["query"]["effects"],
        json!({"by": "mean_return", "bins": 3, "parts": 4, "min_trades": 1})
    );
    let effects = &read["effects"];
    let counted = effects["runs"].as_u64().unwrap();
    assert_eq!(counted + effects["left_out"].as_u64().unwrap(), 40);
    assert_eq!(effects["names"]["rows"].as_array().unwrap().len(), 3);
    assert_eq!(effects["pairs"]["rows"].as_array().unwrap().len(), 3);
    // Each name's parts hold every run counted, in the order of its values.
    for name in ["n", "k", "w"] {
        let bins: Vec<&Value> = effects["bins"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row[0] == name)
            .collect();
        assert_eq!(
            bins.iter().map(|row| row[4].as_u64().unwrap()).sum::<u64>(),
            counted
        );
        assert!(
            bins.windows(2)
                .all(|two| two[0][3].as_f64() < two[1][2].as_f64()),
            "{bins:?}"
        );
    }
    let (status, refused) = run(&{
        let mut grid = vary_query(&[5, 8], &[20, 40]);
        grid["effects"] = json!({});
        grid
    });
    assert_eq!(status, 400, "{refused}");
    // `narrow`: the sample's runs first (stage 0, the same), then stages of points around
    // the places that did best, inside their boxes and the ranges.
    let (status, narrowed) = run(&asked(&|q| {
        q["narrow"] = json!({"by": "sum_return", "around": 2, "runs": 12, "min_trades": 1});
        q["effects"] = json!({});
        q["daily"] = json!(false);
    }));
    assert_eq!(status, 200, "{narrowed}");
    assert_eq!(
        narrowed["query"]["narrow"],
        json!({"by": "sum_return", "stages": 2, "around": 2, "runs": 12, "min_trades": 1})
    );
    assert_eq!(narrowed["runs"]["columns"][0], "stage");
    let all = narrowed["runs"]["rows"].as_array().unwrap();
    let first: Vec<Value> = all
        .iter()
        .filter(|row| row[0] == 0)
        .map(|row| Value::Array(row.as_array().unwrap()[1..].to_vec()))
        .collect();
    assert_eq!(&first, rows);
    let done = narrowed["narrow"]["done"].as_array().unwrap();
    assert_eq!(done.len(), 2, "{narrowed}");
    assert_eq!(narrowed["total_runs"].as_u64().unwrap() as usize, all.len());
    let spans = [
        (3.0, 15.0, false),
        (20.0, 120.0, true),
        (0.001, 0.006, false),
    ];
    for stage in done {
        let at = stage["stage"].as_u64().unwrap();
        let half = stage["half_width"].as_f64().unwrap();
        assert_eq!(half, 0.15 / f64::from(1 << (at - 1)));
        let added: Vec<&Value> = all.iter().filter(|row| row[0] == at).collect();
        assert_eq!(added.len() as u64, stage["runs"].as_u64().unwrap());
        assert!(!added.is_empty() && added.len() <= 12);
        let centres = stage["around"].as_array().unwrap();
        assert!(centres.len() <= 2);
        // Every added point is in the box of one of the stage's places (a whole number is
        // rounded, so half a step more), in shares of the ranges.
        let share = |axis: usize, value: f64| {
            let (from, to, log) = spans[axis];
            if log {
                (value / from).ln() / (to / from).ln()
            } else {
                (value - from) / (to - from)
            }
        };
        for row in added {
            assert!(
                centres.iter().any(|centre| (0..3).all(|axis| {
                    let (a, b) = (
                        share(axis, row[1 + axis].as_f64().unwrap()),
                        share(axis, centre[axis].as_f64().unwrap()),
                    );
                    (a - b).abs() <= half + 0.05
                })),
                "{row} {centres:?}"
            );
            assert!((3..=15).contains(&row[1].as_i64().unwrap()), "{row}");
        }
    }
    // `effects` reads the sample's points only.
    // (The split into parts is made from the query's id, so only what does not read it is
    // the same.)
    let (_, alone) = run(&asked(&|q| {
        q["effects"] = json!({});
        q["daily"] = json!(false);
    }));
    let alone = &alone["effects"];
    for key in ["runs", "bins", "cells"] {
        assert_eq!(narrowed["effects"][key], alone[key], "{key}");
    }
    assert!(
        narrowed["narrow"]["places"]["rows"]
            .as_array()
            .unwrap()
            .len()
            <= 2
    );
    // `alike`: for each place, the runs that did as well as it says and how far they reach
    // by name: the place's own run is one of them.
    let alike = &narrowed["narrow"]["alike"];
    assert_eq!(alike["columns"], json!(["run", "runs", "n", "k", "w"]));
    let found = narrowed["narrow"]["places"]["rows"].as_array().unwrap();
    assert_eq!(alike["rows"].as_array().unwrap().len(), found.len());
    assert!(!found.is_empty());
    for (place, reach) in found.iter().zip(alike["rows"].as_array().unwrap()) {
        assert_eq!(place[0], reach[0]);
        assert!(reach[1].as_u64().unwrap() >= 1);
        let own = &all[place[0].as_u64().unwrap() as usize];
        for axis in 0..3 {
            let value = own[1 + axis].as_f64().unwrap();
            let (low, high) = (
                reach[2 + axis][0].as_f64().unwrap(),
                reach[2 + axis][1].as_f64().unwrap(),
            );
            assert!(low <= value && value <= high, "{reach} {own}");
        }
    }
    // `read`: what the places were chosen among, in numbers, counted here from the rows.
    let read = &narrowed["narrow"]["read"];
    let least = read["min_trades"].as_u64().unwrap();
    let named = narrowed["runs"]["columns"].as_array().unwrap();
    let by = named
        .iter()
        .position(|c| *c == narrowed["narrow"]["by"])
        .unwrap();
    let trades_at = named.iter().position(|c| c == "trades").unwrap();
    let enough: Vec<&Value> = all
        .iter()
        .filter(|row| row[trades_at].as_u64().unwrap() >= least)
        .collect();
    let figures: Vec<f64> = enough.iter().filter_map(|row| row[by].as_f64()).collect();
    assert_eq!(read["runs"], all.len());
    assert_eq!(read["with_min_trades"], enough.len());
    assert_eq!(
        read["most_trades"].as_u64(),
        all.iter().map(|row| row[trades_at].as_u64().unwrap()).max()
    );
    assert_eq!(read["counted"], figures.len());
    assert_eq!(
        read["positive"],
        figures.iter().filter(|v| **v > 0.0).count()
    );
    assert_eq!(
        read["best"].as_f64(),
        figures.iter().copied().reduce(f64::max)
    );
    let median = read["median"].as_f64().unwrap();
    assert!(figures.iter().filter(|v| **v <= median).count() * 2 >= figures.len());
    assert!(figures.iter().filter(|v| **v >= median).count() * 2 >= figures.len());
    // No run with that many trades: no place, and the numbers say so.
    let (status, none) = run(&asked(&|q| {
        q["narrow"]["min_trades"] = json!(1_000_000);
    }));
    assert_eq!(status, 200, "{none}");
    assert!(
        none["narrow"]["places"]["rows"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let read = &none["narrow"]["read"];
    assert_eq!(
        (&read["with_min_trades"], &read["counted"]),
        (&json!(0), &json!(0))
    );
    assert!(read["median"].is_null() && read["best"].is_null());
    assert!(read["most_trades"].as_u64().unwrap() < 1_000_000);
    // `daily`: a row says `day_ratio` too, the mean of the days' returns over their
    // deviation (the days without a trade are 0), and it can be what the places are read by.
    let (status, daily) = run(&asked(&|q| {
        q["daily"] = json!(true);
        q["days"] = json!(true);
        q["narrow"] = json!({"by": "day_ratio", "around": 2, "runs": 12, "min_trades": 1});
    }));
    assert_eq!(status, 200, "{daily}");
    assert_eq!(daily["query"]["daily"], true);
    assert!(sampled["query"].get("daily").is_none());
    let columns = daily["runs"]["columns"].as_array().unwrap();
    assert_eq!(columns.last().unwrap(), "day_ratio");
    assert_eq!(daily["narrow"]["places"]["columns"][2], "day_ratio");
    let ratios = daily["runs"]["rows"].as_array().unwrap();
    // The bars are 4,000 minutes from 09:00 of a Monday: three trading days have one.
    let closed = daily["run_days"]["rows"].as_array().unwrap();
    for (run, row) in ratios.iter().enumerate().take(40) {
        let sums: Vec<f64> = closed
            .iter()
            .filter(|day| day[0] == run)
            .map(|day| day[3].as_f64().unwrap())
            .collect();
        // Without the last column the row is the sample's (after `stage`).
        let said = row.as_array().unwrap();
        assert_eq!(said[1..said.len() - 1], rows[run].as_array().unwrap()[..]);
        let days = 3.0;
        let mean = sums.iter().sum::<f64>() / days;
        let variance =
            (sums.iter().map(|s| s * s).sum::<f64>() - days * mean * mean) / (days - 1.0);
        match said.last().unwrap().as_f64() {
            Some(ratio) => {
                assert!(
                    (ratio - mean / variance.sqrt()).abs() < 1e-9,
                    "{run} {ratio} {sums:?}"
                )
            }
            None => assert!(variance <= 0.0, "{run} {sums:?}"),
        }
    }
    let (status, refused) = run(&asked(&|q| q["daily"] = json!(1)));
    assert_eq!(status, 400, "{refused}");
    // `fresh`: so many of a stage's runs are new points of the sample's own sequence, over
    // the whole ranges; and the stages may be many (the boxes stop halving after the fourth).
    let (status, going_on) = run(&asked(&|q| {
        q["narrow"] = json!({"by": "sum_return", "stages": 6, "runs": 12, "fresh": 6,
            "min_trades": 1});
        q["daily"] = json!(false);
    }));
    assert_eq!(status, 200, "{going_on}");
    assert_eq!(going_on["query"]["narrow"]["fresh"], 6);
    let stages = going_on["narrow"]["done"].as_array().unwrap();
    assert_eq!(stages.len(), 6, "{stages:?}");
    assert_eq!(stages[3]["half_width"], 0.01875);
    assert_eq!(stages[4]["half_width"], 0.01875);
    assert_eq!(stages[5]["half_width"], 0.01875);
    // The new points are those a longer sample of the same seed has after the first 40.
    let (_, longer) = run(&asked(&|q| {
        q["sample"] = json!({"runs": 40 + 6 * 6});
        q["daily"] = json!(false);
    }));
    let values = |row: &Value, from: usize| row.as_array().unwrap()[from..from + 3].to_vec();
    let later: Vec<Vec<Value>> = longer["runs"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| values(row, 0))
        .collect();
    let rows = going_on["runs"]["rows"].as_array().unwrap();
    let mut new_points = 0;
    for stage in stages {
        let fresh = stage["fresh"].as_u64().unwrap() as usize;
        assert!((1..=6).contains(&fresh), "{stage}");
        let of: Vec<&Value> = rows.iter().filter(|row| row[0] == stage["stage"]).collect();
        assert_eq!(of.len() as u64, stage["runs"].as_u64().unwrap());
        // The new points come after those around the places.
        for row in &of[of.len() - fresh..] {
            assert!(later.contains(&values(row, 1)), "{row}");
            new_points += 1;
        }
    }
    assert!(new_points > 30, "{new_points}");
    // A stage of new points alone goes on where no run is a place.
    let (status, alone) = run(&asked(&|q| {
        q["narrow"] = json!({"by": "sum_return", "stages": 2, "runs": 6, "fresh": 6,
            "min_trades": 1_000_000});
        q["daily"] = json!(false);
    }));
    assert_eq!(status, 200, "{alone}");
    assert_eq!(alone["narrow"]["done"].as_array().unwrap().len(), 2);
    assert_eq!(alone["narrow"]["done"][0]["around"], json!([]));
    let (status, refused) = run(&asked(&|q| q["narrow"] = json!({"by": "day_ratio"})));
    assert_eq!(status, 400, "{refused}");
    // `hold`: the runs end where the stretch held begins, and the places found are tried
    // once on it. Each is the `fx_trial` of its values on that period.
    let (status, held) = run(&asked(&|q| {
        q["narrow"] = json!({"by": "sum_return", "around": 2, "runs": 12, "min_trades": 1});
        q["hold"] = json!({"from": "2024-03-20", "all": true});
    }));
    assert_eq!(status, 200, "{held}");
    assert_eq!(
        held["query"]["hold"],
        json!({"from": "2024-03-20T00:00+09:00", "all": true})
    );
    assert_eq!(held["query"]["to"], "2024-03-22T00:00+09:00");
    // The query kept runs again as it is.
    let (status, again) = run(&held["query"]);
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["query_id"], held["query_id"]);
    let all = held["runs"]["rows"].as_array().unwrap();
    assert_eq!(held["total_runs"].as_u64().unwrap() as usize, all.len());
    // The queries before tried these rules, on the days now held; none held them.
    let earlier = &held["tried_before"];
    assert!(earlier["queries"].as_u64().unwrap() >= 3, "{earlier}");
    assert!(
        earlier["runs"].as_u64().unwrap() >= 40 * earlier["queries"].as_u64().unwrap(),
        "{earlier}"
    );
    assert!(
        earlier["added_at_most"].as_u64().unwrap() >= 24,
        "{earlier}"
    );
    let looks = &held["hold"]["looks_before"];
    assert_eq!(looks["searched"], earlier["queries"], "{looks}");
    assert_eq!(looks["held"], 0);
    // The trials of chosen values run below on the days held are counted by the next query.
    let mut by_hand = std::collections::BTreeSet::new();
    let places = held["hold"]["places"]["rows"].as_array().unwrap();
    assert_eq!(
        places.len(),
        2 * held["narrow"]["places"]["rows"].as_array().unwrap().len()
    );
    assert!(!places.is_empty(), "{held}");
    assert_eq!(held["hold"]["places"]["columns"][2], "trades");
    for row in places {
        let of = &all[row[0].as_u64().unwrap() as usize];
        let mut one = vary_query(&[5, 8], &[20, 40]);
        one["kind"] = json!("fx_trial");
        one.as_object_mut().unwrap().remove("vary");
        one["let"]["fast"] = json!(format!("ema(m.close, {}, start=first)", of[1]));
        one["let"]["slow"] = json!(format!("ema(m.close, {}, start=first)", of[2]));
        one["long"]["stop_loss"] = of[3].clone();
        one["short"]["stop_loss"] = of[3].clone();
        if row[1] == "search" {
            one["to"] = json!("2024-03-20");
            // The search reads nothing of the stretch held.
            one["until"] = json!("2024-03-20");
            assert_eq!(row.as_array().unwrap()[2..], of.as_array().unwrap()[4..]);
        } else {
            assert_eq!(row[1], "hold");
            one["from"] = json!("2024-03-20");
        }
        let (status, alone) = run(&one);
        if row[1] == "hold" {
            by_hand.insert(alone["query_id"].as_str().unwrap().to_owned());
        }
        assert_eq!(status, 200, "{alone}");
        for (place, name) in ["trades", "wins", "losses", "win_rate", "sum_return"]
            .iter()
            .enumerate()
        {
            assert_eq!(
                row[2 + place],
                alone["summary"]["all"][*name],
                "{name} {row}"
            );
        }
    }
    let family = &held["hold"]["sample"];
    assert_eq!(family["by"], "sum_return");
    assert_eq!(family["runs"], 40);
    let lines = family["rows"].as_array().unwrap();
    assert_eq!(
        (&lines[0][0], &lines[1][0]),
        (&json!("search"), &json!("hold"))
    );
    assert_eq!(
        lines[0][1].as_u64().unwrap() + family["left_out"].as_u64().unwrap(),
        40
    );
    assert!(lines[1][1].as_u64().unwrap() <= lines[0][1].as_u64().unwrap());
    assert!(
        family["rank_corr"]
            .as_f64()
            .is_some_and(|c| (-1.0..=1.0).contains(&c)),
        "{family}"
    );
    // Without `all` only the places are tried on the stretch held.
    let (status, few) = run(&asked(&|q| {
        q["narrow"] = json!({"by": "sum_return", "around": 2, "runs": 12, "min_trades": 1});
        q["hold"] = json!({"from": "2024-03-20"});
    }));
    assert_eq!(status, 200, "{few}");
    assert_eq!(few["hold"]["places"], held["hold"]["places"]);
    // The one before held the same days.
    assert_eq!(few["hold"]["looks_before"]["held"], 1);
    // The trials of chosen values on the days held: each query once, those on the days
    // searched not at all.
    assert!(!by_hand.is_empty());
    assert_eq!(
        few["hold"]["looks_before"]["trials"].as_u64().unwrap(),
        looks["trials"].as_u64().unwrap() + by_hand.len() as u64,
        "{}",
        few["hold"]["looks_before"]
    );
    assert_eq!(
        few["tried_before"]["queries"].as_u64().unwrap(),
        earlier["queries"].as_u64().unwrap() + 1
    );
    assert!(few["hold"].get("sample").is_none());
    assert_eq!(few["runs"], held["runs"]);
    for wrong in [
        asked(&|q| q["hold"] = json!({"from": "2024-03-20"})),
        asked(&|q| {
            q["narrow"] = json!({});
            q["hold"] = json!({"from": "2024-03-18"});
        }),
        asked(&|q| {
            q["narrow"] = json!({});
            q["hold"] = json!({"from": "2024-03-22"});
        }),
        asked(&|q| {
            q["narrow"] = json!({});
            q["hold"] = json!({"from": "2024-03-20", "runs": 3});
        }),
        asked(&|q| {
            q["narrow"] = json!({});
            q["days"] = json!(true);
            q["hold"] = json!({"from": "2024-03-20"});
        }),
    ] {
        let (status, refused) = run(&wrong);
        assert_eq!(status, 400, "{refused}");
        assert_eq!(refused["error"]["code"], "QQL_INVALID_QUERY", "{wrong}");
    }
    for wrong in [
        asked(&|q| {
            q["narrow"] = json!({});
            q["chance"] = json!({"draws": 100});
        }),
        asked(&|q| q["narrow"] = json!({"runs": 5_000})),
        {
            let mut grid = vary_query(&[5, 8], &[20, 40]);
            grid["narrow"] = json!({});
            grid
        },
    ] {
        let (status, refused) = run(&wrong);
        assert_eq!(status, 400, "{refused}");
    }
    for wrong in [
        asked(&|q| q["refine"] = json!({})),
        asked(&|q| q["roll"] = json!({"learn": 1, "apply": 1})),
        asked(&|q| q["vary"][0] = json!({"name": "n", "values": [5, 8]})),
        asked(&|q| {
            q["vary"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name": "z", "from": 1, "to": 2}));
        }),
        asked(&|q| {
            q.as_object_mut().unwrap().remove("sample");
        }),
    ] {
        let (status, refused) = run(&wrong);
        assert_eq!(status, 400, "{refused}");
        assert_eq!(refused["error"]["code"], "QQL_INVALID_QUERY", "{wrong}");
    }
    // Every successful run of these left its row in the ledger of tries.
    let kinds = ["fx_trial_vary", "fx_trial", "fx_trial_pairs", "portfolio"];
    let rows = the_ledger_of_tries_follows_the_history(&env.data_root(), &kinds);
    assert!(rows >= 4, "{rows} rows");
    // The maintenance command finds the two the same, and writes a lost ledger again from
    // the history.
    let same = "in the history only: 0; in the ledger only: 0; different: 0";
    let checked = env.qrp(&["qql-tried", "check"]);
    assert!(
        checked.contains(&format!("ledger: {rows} rows")),
        "{checked}"
    );
    assert!(checked.contains(same), "{checked}");
    let ledger = env.data_root().join("qql").join("tried.jsonl");
    let kept = std::fs::read(&ledger).unwrap();
    std::fs::remove_file(&ledger).unwrap();
    let lost = env.qrp(&["qql-tried", "check"]);
    assert!(
        lost.contains(&format!(
            "ledger: 0 rows (0 lines unreadable); in the history only: {rows};"
        )),
        "{lost}"
    );
    let rebuilt = env.qrp(&["qql-tried", "rebuild"]);
    assert!(rebuilt.contains(&format!("wrote {rows} rows")), "{rebuilt}");
    assert_eq!(std::fs::read(&ledger).unwrap(), kept);
    assert!(env.data_root().join("qql").join("tried.rebuilt").exists());
    assert!(env.qrp(&["qql-tried", "check"]).contains(same));
}

/// A sweep that is going is listed and can be asked to stop: the runs not begun yet are not
/// run, its answer is `QQL_CANCELLED`, and the history keeps that.
#[test]
fn a_varied_fx_trial_that_is_going_is_stopped_when_asked() {
    let env = Env::start();
    ingest(&env.data_root());
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    more.add_fx_bars("USD_JPY", &wandering_fx_bars(8_000))
        .unwrap();
    more.publish().unwrap();
    assert_eq!(env.ok("GET", "/api/qql/jobs", None)["jobs"], json!([]));
    env.refused(
        "POST",
        "/api/qql/jobs/1/cancel",
        json!({}),
        404,
        "QQL_JOB_NOT_FOUND",
    );
    // 5,000 runs: long enough to be asked to stop while going.
    let fast: Vec<u32> = (2..52).collect();
    let slow: Vec<u32> = (60..160).collect();
    let mut query = vary_query(&fast, &slow);
    query["to"] = json!("2024-03-30");
    let (lines, asked) = std::thread::scope(|scope| {
        let going = scope.spawn(|| {
            let (status, _, text) = env.raw(
                "POST",
                "/api/qql/run",
                Some(json!({"query": query, "stream": true})),
            );
            assert_eq!(status, 200, "{text}");
            text.lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .collect::<Vec<_>>()
        });
        let begun = std::time::Instant::now();
        let asked = loop {
            let jobs = env.ok("GET", "/api/qql/jobs", None);
            if let Some(job) = jobs["jobs"].get(0) {
                assert_eq!(job["kind"], "fx_trial_vary");
                assert_eq!(job["total_runs"], 5_000);
                assert_eq!(job["cancel_requested"], false);
                assert_eq!(job["finish_requested"], false);
                let number = job["job"].as_u64().unwrap();
                // A grid has no stages to leave out: it can only be stopped.
                env.refused(
                    "POST",
                    &format!("/api/qql/jobs/{number}/finish"),
                    json!({}),
                    409,
                    "QQL_JOB_NOT_STAGED",
                );
                break env.ok(
                    "POST",
                    &format!("/api/qql/jobs/{number}/cancel"),
                    Some(json!({})),
                );
            }
            assert!(
                begun.elapsed() < Duration::from_secs(60),
                "no job is listed"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        (going.join().unwrap(), asked)
    });
    assert_eq!(asked["cancel_requested"], true);
    assert_eq!(lines[0]["job"], asked["job"]);
    let last = lines.last().unwrap();
    assert_eq!(last["type"], "error", "{last}");
    assert_eq!(last["error"]["code"], "QQL_CANCELLED");
    // The rows before it stopped came, and fewer than all.
    let done: usize = lines
        .iter()
        .filter(|line| line["type"] == "rows")
        .map(|line| line["rows"].as_array().unwrap().len())
        .sum();
    assert!(done < 5_000, "{done}");
    assert_eq!(env.ok("GET", "/api/qql/jobs", None)["jobs"], json!([]));
}

/// A search with `narrow` that is going can be asked to add no more stages: the stage going
/// runs to its end, and the answer is that of the same query with the stages done (here
/// none: `stages: 0`), kept as that query. Asking for that query again says the same.
#[test]
fn a_narrowing_fx_search_that_is_going_is_finished_with_the_stages_done() {
    let env = Env::start();
    ingest(&env.data_root());
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    more.add_fx_bars("USD_JPY", &wandering_fx_bars(4_000))
        .unwrap();
    more.publish().unwrap();
    env.refused(
        "POST",
        "/api/qql/jobs/1/finish",
        json!({}),
        404,
        "QQL_JOB_NOT_FOUND",
    );
    let mut query = vary_query(&[5, 8], &[20, 40]);
    query["vary"] = json!([
        {"name": "n", "from": 3, "to": 15, "whole": true},
        {"name": "k", "from": 20, "to": 120, "whole": true, "scale": "log"},
    ]);
    query["sample"] = json!({"runs": 200});
    query["narrow"] = json!({"by": "sum_return", "stages": 3, "runs": 12, "min_trades": 1});
    query["daily"] = json!(false);
    let (lines, asked) = std::thread::scope(|scope| {
        let going = scope.spawn(|| {
            let (status, _, text) = env.raw(
                "POST",
                "/api/qql/run",
                Some(json!({"query": query, "stream": true})),
            );
            assert_eq!(status, 200, "{text}");
            text.lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .collect::<Vec<_>>()
        });
        let begun = std::time::Instant::now();
        let asked = loop {
            let jobs = env.ok("GET", "/api/qql/jobs", None);
            if let Some(job) = jobs["jobs"].get(0) {
                let number = job["job"].as_u64().unwrap();
                break env.ok(
                    "POST",
                    &format!("/api/qql/jobs/{number}/finish"),
                    Some(json!({})),
                );
            }
            assert!(
                begun.elapsed() < Duration::from_secs(60),
                "no job is listed"
            );
            std::thread::sleep(Duration::from_millis(1));
        };
        (going.join().unwrap(), asked)
    });
    assert_eq!(asked["finish_requested"], true);
    assert_eq!(asked["cancel_requested"], false);
    // Asked while the sample was going: no stage was added.
    let said = &lines[lines.len() - 2];
    assert_eq!(*said, json!({"type": "finished", "stages": 0}));
    assert!(
        lines.iter().all(|line| line["type"] != "stage"),
        "{lines:?}"
    );
    let last = lines.last().unwrap();
    assert_eq!(last["type"], "done", "{last}");
    let result = &last["result"];
    assert_eq!(result["query"]["narrow"]["stages"], 0);
    // The runs of the sample alone (points that fall on the same whole numbers are one run).
    let rows = result["runs"]["rows"].as_array().unwrap();
    assert!(rows.iter().all(|row| row[0] == 0), "{rows:?}");
    assert_eq!(result["total_runs"].as_u64().unwrap() as usize, rows.len());
    assert_eq!(result["narrow"]["done"], json!([]));
    assert!(result["narrow"]["places"]["rows"].is_array(), "{result}");
    // The same as asking for no stages from the start.
    query["narrow"]["stages"] = json!(0);
    let again = env.ok("POST", "/api/qql/run", Some(json!({"query": query})));
    for key in ["query_id", "query", "runs", "narrow", "result_digest"] {
        assert_eq!(result[key], again[key], "{key}");
    }
    // More than the most is still refused.
    query["narrow"]["stages"] = json!(21);
    let (status, refused) = env.call("POST", "/api/qql/run", Some(json!({"query": query})));
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["error"]["code"], "QQL_INVALID_QUERY");
}

/// The days of `roll` and `chance` are the period's: bars held after `to` add none.
#[test]
fn a_varied_fx_trial_rolls_and_draws_over_the_days_of_its_period_only() {
    let env = Env::start();
    ingest(&env.data_root());
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    // Minutes one after another from 09:00 of Monday 2024-03-18, into Saturday.
    more.add_fx_bars("USD_JPY", &wandering_fx_bars(8_000))
        .unwrap();
    more.publish().unwrap();
    let asked = |to: &str| {
        let mut query = vary_query(&[5, 8], &[20, 40]);
        query["to"] = json!(to);
        query["roll"] = json!({"learn": 1, "apply": 1, "min_trades": 0});
        query["chance"] = json!({"draws": 100});
        env.ok("POST", "/api/qql/run", Some(json!({"query": query})))
    };
    let whole = asked("2024-03-30");
    assert_eq!(whole["roll"]["days"], 6, "{whole}");
    // Up to Thursday 00:00: the trading days of Monday, Tuesday and Wednesday.
    let cut = asked("2024-03-21");
    assert_eq!(cut["roll"]["days"], 3, "{cut}");
    assert_eq!(cut["chance"]["days"], 3);
    let rows = cut["roll"]["steps"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1][4], "2024-03-20");
}

/// Runs × bars of the period over the limit are refused before any run, with how many runs
/// the period takes; the same runs over a shorter period go.
#[test]
fn a_varied_fx_trial_of_too_many_runs_for_its_period_is_refused() {
    let env = Env::start();
    ingest(&env.data_root());
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    more.add_fx_bars("USD_JPY", &wandering_fx_bars(410_000))
        .unwrap();
    more.publish().unwrap();
    // 9,900 runs: within the most runs, and over the limit (4 billion) with 410,000 bars.
    let fast: Vec<u32> = (2..101).collect();
    let slow: Vec<u32> = (110..210).collect();
    let mut query = vary_query(&fast, &slow);
    query["to"] = json!("2024-12-31");
    let (status, refused) = env.call(
        "POST",
        "/api/qql/run",
        Some(json!({"query": query.clone()})),
    );
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["error"]["code"], "QQL_TOO_LARGE");
    let message = refused["error"]["message"].as_str().unwrap();
    assert!(message.contains("9900通り"), "{message}");
    assert!(message.contains("通りまで"), "{message}");
    // Asked as a stream, the refusal is the line after `start`.
    let (status, _, text) = env.raw(
        "POST",
        "/api/qql/run",
        Some(json!({"query": query, "stream": true})),
    );
    assert_eq!(status, 200, "{text}");
    let last: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    assert_eq!(last["type"], "error", "{last}");
    assert_eq!(last["error"]["code"], "QQL_TOO_LARGE");
}

/// `refine` of a varied trial: after the grid, stages around the points that did best, their
/// rows marked with the stage, each the row of the trial of its values; told as lines of a
/// stream too.
#[test]
fn a_varied_fx_trial_refines_around_what_did_best_in_stages() {
    let env = Env::start();
    ingest(&env.data_root());
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    more.add_fx_bars("USD_JPY", &wandering_fx_bars(1_500))
        .unwrap();
    more.publish().unwrap();
    let mut query = vary_query(&[4, 8, 12], &[20, 30, 40]);
    query["refine"] = json!({"around": 2, "min_trades": 0});
    let whole = env.ok("POST", "/api/qql/run", Some(json!({"query": query})));
    let columns = whole["runs"]["columns"].as_array().unwrap();
    assert_eq!(columns[..3], [json!("stage"), json!("n"), json!("k")]);
    let rows = whole["runs"]["rows"].as_array().unwrap();
    assert_eq!(whole["total_runs"], rows.len());
    assert_eq!(rows.iter().filter(|row| row[0] == 0).count(), 9);
    assert!(rows.len() > 9, "{whole}");
    assert_eq!(whole["query"]["refine"]["stages"], 2);
    let done = whole["refine"]["done"].as_array().unwrap();
    assert!(!done.is_empty() && done.len() <= 2, "{whole}");
    assert_eq!(
        done.iter()
            .map(|d| d["runs"].as_u64().unwrap())
            .sum::<u64>() as usize,
        rows.len() - 9
    );
    // No pair of values is tried twice, and the values between are whole.
    let mut tried: Vec<(u64, u64)> = rows
        .iter()
        .map(|row| (row[1].as_u64().unwrap(), row[2].as_u64().unwrap()))
        .collect();
    tried.sort_unstable();
    tried.dedup();
    assert_eq!(tried.len(), rows.len());
    // A row of a later stage is the trial of its values.
    let later = rows.iter().find(|row| row[0] == 1).unwrap();
    let mut one = query.clone();
    one["kind"] = json!("fx_trial");
    one.as_object_mut().unwrap().remove("vary");
    one.as_object_mut().unwrap().remove("refine");
    one["let"]["fast"] = json!(format!("ema(m.close, {}, start=first)", later[1]));
    one["let"]["slow"] = json!(format!("ema(m.close, {}, start=first)", later[2]));
    let alone = env.ok("POST", "/api/qql/run", Some(json!({"query": one})));
    let all = &alone["summary"]["all"];
    assert_eq!(later[3], all["trades"]);
    assert_eq!(later[9], all["sum_pips"]);
    // As a stream: the most runs at the start, a line where each stage begins, and the rows
    // of the lines one after another are the rows of the answer.
    let (status, _, text) = env.raw(
        "POST",
        "/api/qql/run",
        Some(json!({"query": query, "stream": true})),
    );
    assert_eq!(status, 200, "{text}");
    let lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines[0]["total_runs"], 9);
    assert_eq!(lines[0]["max_runs"], 9 + 2 * 2 * 8);
    let mut streamed: Vec<Value> = Vec::new();
    let mut stages: Vec<Value> = Vec::new();
    for line in &lines[1..lines.len() - 1] {
        if line["type"] == "stage" {
            // Every row before a stage's line is of an earlier stage.
            assert!(
                streamed
                    .iter()
                    .all(|row| row[0].as_u64() < line["stage"].as_u64())
            );
            let mut told = line.clone();
            told.as_object_mut().unwrap().remove("type");
            stages.push(told);
        } else {
            assert_eq!(line["type"], "rows", "{line}");
            streamed.extend(line["rows"].as_array().unwrap().iter().cloned());
            assert_eq!(line["done"], streamed.len());
        }
    }
    assert_eq!(&streamed, rows);
    assert_eq!(&stages, done);
    assert_eq!(lines.last().unwrap()["result"]["runs"], whole["runs"]);
}

/// The broker's commission of a fill, given as a share of its amount, is taken from every
/// trade twice (the entry and the exit) and counted in what the trades paid. Not given, or 0,
/// the query and its answer are the ones before.
#[test]
fn a_commission_rate_is_taken_from_each_fill_of_an_fx_trial() {
    let env = Env::start();
    ingest(&env.data_root());
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    more.add_fx_bars("USD_JPY", &wandering_fx_bars(1_500))
        .unwrap();
    more.publish().unwrap();
    let run = |rate: Option<f64>| {
        let mut query = vary_query(&[5, 8], &[20, 30, 40]);
        query["days"] = json!(true);
        if let Some(rate) = rate {
            query["commission_rate"] = json!(rate);
        }
        env.ok("POST", "/api/qql/run", Some(json!({"query": query})))
    };
    let (plain, zero, charged) = (run(None), run(Some(0.0)), run(Some(0.00002)));
    assert_eq!(zero["query_id"], plain["query_id"]);
    assert_eq!(zero["runs"], plain["runs"]);
    assert!(plain["query"].get("commission_rate").is_none(), "{plain}");
    assert_eq!(charged["query"]["commission_rate"], 0.00002);
    assert_ne!(charged["query_id"], plain["query_id"]);
    let column = |answer: &Value, table: &str, name: &str| {
        answer[table]["columns"]
            .as_array()
            .unwrap()
            .iter()
            .position(|c| c == name)
            .unwrap_or_else(|| panic!("{table}.{name}"))
    };
    let (trades, sum) = (
        column(&plain, "runs", "trades"),
        column(&plain, "runs", "sum_return"),
    );
    let rows = |answer: &Value| answer["runs"]["rows"].as_array().unwrap().clone();
    let mut traded = 0.0;
    for (before, after) in rows(&plain).iter().zip(rows(&charged)) {
        // The commission moves no fill: the trades are the same ones.
        let n = before[trades].as_f64().unwrap();
        assert_eq!(after[trades].as_f64().unwrap(), n);
        let less = before[sum].as_f64().unwrap() - after[sum].as_f64().unwrap();
        // Twice the rate a trade, on prices that moved little between its two fills.
        assert!(
            (less - 2.0 * 0.00002 * n).abs() <= 0.01 * 2.0 * 0.00002 * n,
            "{n} trades: {less}"
        );
        traded += n;
    }
    assert!(traded > 0.0);
    // What the trades paid grew by the same amount.
    let cost = column(&plain, "run_days", "cost_return");
    let paid = |answer: &Value| -> f64 {
        answer["run_days"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|day| day[cost].as_f64().unwrap())
            .sum()
    };
    let more_paid = paid(&charged) - paid(&plain);
    assert!(
        (more_paid - 2.0 * 0.00002 * traded).abs() <= 0.01 * 2.0 * 0.00002 * traded,
        "{more_paid}"
    );
    // A rate that is no share of an amount is refused.
    let mut query = vary_query(&[5, 8], &[20, 30, 40]);
    query["commission_rate"] = json!(0.5);
    let refused = env.refused(
        "POST",
        "/api/qql/run",
        json!({"query": query}),
        400,
        "QQL_INVALID_QUERY",
    );
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("commission_rate"),
        "{refused}"
    );
}

/// `days` of a varied trial: `run_days` says each run's trades by the trading day they were
/// closed on and by the one they were entered on, and the days of a run add up to its row. A query without it says what it
/// said before.
#[test]
fn a_varied_fx_trial_says_its_runs_by_the_day_when_asked() {
    let env = Env::start();
    ingest(&env.data_root());
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    // From 09:00 of a Monday to 10:00 of the next day.
    more.add_fx_bars("USD_JPY", &wandering_fx_bars(1_500))
        .unwrap();
    more.publish().unwrap();
    let plain = env.ok(
        "POST",
        "/api/qql/run",
        Some(json!({"query": vary_query(&[5, 8], &[20, 30, 40])})),
    );
    assert!(plain.get("run_days").is_none(), "{plain}");
    let mut query = vary_query(&[5, 8], &[20, 30, 40]);
    query["days"] = json!(true);
    let whole = env.ok(
        "POST",
        "/api/qql/run",
        Some(json!({"query": query.clone()})),
    );
    assert_eq!(whole["runs"], plain["runs"]);
    assert_eq!(whole["query"]["days"], true);
    assert_ne!(whole["query_id"], plain["query_id"]);
    assert_eq!(
        whole["run_days"]["columns"],
        json!([
            "run",
            "day",
            "trades",
            "sum_return",
            "sum_pips",
            "entered",
            "entered_sum_return",
            "entered_sum_pips",
            "cost_return",
            "cost_pips"
        ])
    );
    let days = whole["run_days"]["rows"].as_array().unwrap();
    let rows = whole["runs"]["rows"].as_array().unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for (run, row) in rows.iter().enumerate() {
        let of: Vec<&Value> = days.iter().filter(|day| day[0] == run).collect();
        // In the order of the days, each once.
        let dates: Vec<&str> = of.iter().map(|day| day[1].as_str().unwrap()).collect();
        assert!(dates.windows(2).all(|pair| pair[0] < pair[1]), "{dates:?}");
        seen.extend(dates.iter().map(|date| (*date).to_owned()));
        let trades: u64 = of.iter().map(|day| day[2].as_u64().unwrap()).sum();
        assert_eq!(json!(trades), row[2], "run {run}");
        assert!(
            of.iter()
                .all(|day| day[2].as_u64().unwrap() + day[5].as_u64().unwrap() > 0)
        );
        // The trades closed on a day paid something (the spread).
        for day in &of {
            let (closed, paid) = (day[2].as_f64().unwrap(), day[9].as_f64().unwrap());
            assert!(paid >= 0.0 && (closed > 0.0) == (paid > 0.0), "{day}");
        }
        // Every trade closed was entered on a day of the table too.
        let entered: u64 = of.iter().map(|day| day[5].as_u64().unwrap()).sum();
        assert_eq!(entered, trades, "run {run}");
        let entered_pips: f64 = of.iter().map(|day| day[7].as_f64().unwrap()).sum();
        assert!(
            (entered_pips - row[8].as_f64().unwrap()).abs() < 1e-6,
            "run {run}"
        );
        let pips: f64 = of.iter().map(|day| day[4].as_f64().unwrap()).sum();
        assert!((pips - row[8].as_f64().unwrap()).abs() < 1e-6, "run {run}");
        let gain: f64 = of.iter().map(|day| day[3].as_f64().unwrap()).sum();
        assert!((gain - row[6].as_f64().unwrap()).abs() < 1e-9, "run {run}");
    }
    // The bars are of two trading days (cut at 06:00 of Japan's).
    assert_eq!(
        seen.into_iter().collect::<Vec<_>>(),
        ["2024-03-18", "2024-03-19"]
    );
    assert!(
        whole["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap().contains("run_days"))
    );
    query["days"] = json!("yes");
    let (status, refused) = env.call("POST", "/api/qql/run", Some(json!({"query": query})));
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["error"]["code"], "QQL_INVALID_QUERY");
}

/// `roll` of a varied trial: each stretch of trading days is given the run chosen from the
/// days before it, and what the stretch says is that run's trades entered in it (the same
/// figures as `run_days`). A query without it says what it said before.
#[test]
fn a_varied_fx_trial_rolls_the_run_chosen_before_over_the_days_after() {
    let env = Env::start();
    ingest(&env.data_root());
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    // Minutes one after another from 09:00 of a Monday: several trading days.
    more.add_fx_bars("USD_JPY", &wandering_fx_bars(8_000))
        .unwrap();
    more.publish().unwrap();
    let mut query = vary_query(&[5, 8, 12], &[20, 30, 40]);
    query["to"] = json!("2024-03-30");
    query["days"] = json!(true);
    let plain = env.ok(
        "POST",
        "/api/qql/run",
        Some(json!({"query": query.clone()})),
    );
    assert!(plain.get("roll").is_none(), "{plain}");
    query["roll"] = json!({"learn": 2, "apply": 1, "min_trades": 0});
    let whole = env.ok(
        "POST",
        "/api/qql/run",
        Some(json!({"query": query.clone()})),
    );
    assert_eq!(whole["runs"], plain["runs"]);
    assert_eq!(whole["run_days"], plain["run_days"]);
    assert_eq!(
        whole["query"]["roll"],
        json!({"learn": 2, "apply": 1, "start": 2, "by": "sum_pips", "min_trades": 0})
    );
    let roll = &whole["roll"];
    let days = roll["days"].as_u64().unwrap() as usize;
    assert!(days >= 5, "{roll}");
    let steps = roll["steps"]["rows"].as_array().unwrap();
    assert_eq!(steps.len(), days - 2);
    assert_eq!(roll["total"]["steps"], steps.len());
    assert_eq!(roll["unused_days"], 0);
    let table = whole["run_days"]["rows"].as_array().unwrap();
    let columns = roll["steps"]["columns"].as_array().unwrap();
    let at = |name: &str| columns.iter().position(|c| c == name).unwrap();
    let (mut trades, mut pips) = (0.0, 0.0);
    for step in steps {
        assert_eq!(step[at("how")], "picked");
        assert_eq!(step[at("apply_from")], step[at("apply_to")]);
        assert!(step[at("learn_to")].as_str() < step[at("apply_from")].as_str());
        // The run's trades entered on the day of the stretch.
        let entered: Vec<&Value> = table
            .iter()
            .filter(|row| row[0] == step[at("run")] && row[1] == step[at("apply_from")])
            .collect();
        let count: f64 = entered.iter().map(|row| row[5].as_f64().unwrap()).sum();
        let gain: f64 = entered.iter().map(|row| row[7].as_f64().unwrap()).sum();
        assert_eq!(step[at("trades")].as_f64().unwrap(), count, "{step}");
        assert!(
            (step[at("sum_pips")].as_f64().unwrap() - gain).abs() < 1e-6,
            "{step}"
        );
        // The values of the run chosen are those of its row.
        let run = step[at("run")].as_u64().unwrap() as usize;
        assert_eq!(step[at("n")], whole["runs"]["rows"][run][0]);
        assert_eq!(step[at("k")], whole["runs"]["rows"][run][1]);
        assert!(step[at("all_min_pips")].as_f64() <= step[at("sum_pips")].as_f64());
        assert!(step[at("sum_pips")].as_f64() <= step[at("all_max_pips")].as_f64());
        trades += count;
        pips += gain;
    }
    let total = &roll["total"];
    assert_eq!(total["chained"]["trades"].as_f64().unwrap(), trades);
    assert!((total["chained"]["sum_pips"].as_f64().unwrap() - pips).abs() < 1e-6);
    assert!(total["best_run"]["sum_pips"].as_f64() <= total["best_steps"]["sum_pips"].as_f64());
    assert!(total["runs_median"]["sum_pips"].as_f64() <= total["best_run"]["sum_pips"].as_f64());
    // Without `days` the table is not in the answer, and the roll is the same.
    query.as_object_mut().unwrap().remove("days");
    let alone = env.ok(
        "POST",
        "/api/qql/run",
        Some(json!({"query": query.clone()})),
    );
    assert!(alone.get("run_days").is_none());
    assert_eq!(alone["roll"], whole["roll"]);
    // As a stream, the roll is in the last line's result.
    let (status, _, text) = env.raw(
        "POST",
        "/api/qql/run",
        Some(json!({"query": query.clone(), "stream": true})),
    );
    assert_eq!(status, 200, "{text}");
    let last: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    assert_eq!(last["result"]["roll"], whole["roll"]);
    // `chance`: how many runs would say as much by chance, the same every time asked.
    let mut drawn = query.clone();
    drawn["chance"] = json!({"draws": 200});
    let first = env.ok(
        "POST",
        "/api/qql/run",
        Some(json!({"query": drawn.clone()})),
    );
    assert_eq!(first["roll"], whole["roll"]);
    assert_eq!(
        first["query"]["chance"],
        json!({"by": "sum_pips", "draws": 200, "block": 5, "centre": "costs"})
    );
    assert_eq!(first["chance"]["days"], roll["days"]);
    let levels = first["chance"]["levels"]["rows"].as_array().unwrap();
    assert_eq!(levels.len(), 3);
    let best = whole["runs"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row[8].as_f64().unwrap())
        .fold(f64::NEG_INFINITY, f64::max);
    assert!((first["chance"]["max"]["observed"].as_f64().unwrap() - best).abs() < 1e-6);
    assert!((levels[0][1].as_f64().unwrap() - best).abs() < 1e-6);
    assert!(levels[0][2].as_u64().unwrap() >= 1);
    let again = env.ok(
        "POST",
        "/api/qql/run",
        Some(json!({"query": drawn.clone()})),
    );
    assert_eq!(again["chance"], first["chance"]);
    // About what the trades paid, chance alone says less than about nothing.
    assert!(first["chance"]["costs"]["median"].as_f64().unwrap() > 0.0);
    drawn["chance"]["centre"] = json!("zero");
    let zero = env.ok("POST", "/api/qql/run", Some(json!({"query": drawn})));
    assert!(
        first["chance"]["max"]["chance_median"].as_f64()
            < zero["chance"]["max"]["chance_median"].as_f64()
    );
    // Neither with `refine`, and not over more days than the period has.
    for key in ["roll", "chance"] {
        let mut both = query.clone();
        both["roll"] = Value::Null;
        both[key] = if key == "roll" {
            json!({"learn": 2, "apply": 1})
        } else {
            json!({})
        };
        both["refine"] = json!({});
        let (status, refused) = env.call("POST", "/api/qql/run", Some(json!({"query": both})));
        assert_eq!(status, 400, "{key}: {refused}");
        assert_eq!(refused["error"]["code"], "QQL_INVALID_QUERY");
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains(&format!("{key} と refine")),
            "{refused}"
        );
    }
    query["roll"] = json!({"learn": 200, "apply": 1});
    let (status, refused) = env.call("POST", "/api/qql/run", Some(json!({"query": query})));
    assert_eq!(status, 400, "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("区間が1つも取れません"),
        "{refused}"
    );
}

/// A varied trial writes one line to the currency log: its pair, frame, number of runs and
/// times, and nothing of a price (docs/spec/qql.md §2.9c).
#[test]
fn a_varied_fx_trial_writes_one_line_to_the_currency_log() {
    let env = Env::start();
    ingest(&env.data_root());
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    more.add_fx_bars("USD_JPY", &wandering_fx_bars(1_500))
        .unwrap();
    more.publish().unwrap();
    env.ok(
        "POST",
        "/api/qql/run",
        Some(json!({"query": vary_query(&[5, 8], &[20, 30, 40])})),
    );
    let mut lines: Vec<Value> = Vec::new();
    for file in std::fs::read_dir(env.data_root().join("fx").join("log")).unwrap() {
        let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
        lines.extend(
            text.lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .filter(|line| line["event"] == "fx_trial_vary"),
        );
    }
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = &lines[0];
    assert_eq!(line["outcome"], "OK");
    assert_eq!(line["pair"], "USD_JPY");
    assert_eq!(line["frame"], "m1");
    assert_eq!(line["runs"], 6);
    assert_eq!(line["priority"], "batch");
    for key in ["at", "elapsed_ms", "queued_ms", "paused_ms", "pauses"] {
        assert!(line[key].is_u64(), "{key}: {line}");
    }
}

#[test]
fn a_varied_fx_trial_asked_as_a_stream_gives_its_rows_as_they_come_and_the_same_answer() {
    let env = Env::start();
    ingest(&env.data_root());
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    more.add_fx_bars("USD_JPY", &wandering_fx_bars(1_500))
        .unwrap();
    more.publish().unwrap();
    let query = vary_query(&[5, 8], &[20, 30, 40]);
    let whole = env.ok("POST", "/api/qql/run", Some(json!({"query": query})));
    let (status, content_type, text) = env.raw(
        "POST",
        "/api/qql/run",
        Some(json!({"query": query, "stream": true})),
    );
    assert_eq!(status, 200, "{text}");
    assert_eq!(content_type, "application/x-ndjson");
    let lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines[0]["type"], "start");
    assert_eq!(lines[0]["total_runs"], 6);
    assert_eq!(lines[0]["columns"], whole["runs"]["columns"]);
    // The number to stop it by, while it goes.
    assert!(lines[0]["job"].as_u64().is_some(), "{}", lines[0]);
    assert_eq!(lines[0].as_object().unwrap().len(), 4);
    // The rows of the lines, one after another, are the rows of the answer, and `done` counts them.
    let mut rows: Vec<Value> = Vec::new();
    for line in &lines[1..lines.len() - 1] {
        assert_eq!(line["type"], "rows", "{line}");
        rows.extend(line["rows"].as_array().unwrap().iter().cloned());
        assert_eq!(line["done"], rows.len());
    }
    assert_eq!(Value::Array(rows), whole["runs"]["rows"]);
    let last = lines.last().unwrap();
    assert_eq!(last["type"], "done", "{last}");
    let streamed = &last["result"];
    // The answer without `stream`, but for what names the run and its time.
    for (key, value) in whole.as_object().unwrap() {
        if !["run_id", "run_page", "elapsed_ms"].contains(&key.as_str()) {
            assert_eq!(&streamed[key], value, "{key}");
        }
    }
    assert_ne!(streamed["run_id"], whole["run_id"]);
    // Kept in the history as a run of its own, and read again.
    let kept = env.ok(
        "GET",
        &format!("/api/qql/runs/{}", streamed["run_id"].as_str().unwrap()),
        None,
    );
    assert_eq!(kept["query"], whole["query"], "{kept}");
    // A query that is refused is refused as without `stream`; only an `fx_trial_vary` takes it.
    let mut bad = query.clone();
    bad["vary"] = json!([]);
    env.refused(
        "POST",
        "/api/qql/run",
        json!({"query": bad, "stream": true}),
        400,
        "QQL_INVALID_QUERY",
    );
    let mut one = query.clone();
    one["kind"] = json!("fx_trial");
    one.as_object_mut().unwrap().remove("vary");
    for body in [
        json!({"query": one, "stream": true}),
        json!({"query": query, "stream": "yes"}),
    ] {
        env.refused("POST", "/api/qql/run", body, 400, "QQL_INVALID_QUERY");
    }
}

#[test]
fn an_fx_trial_is_tried_with_each_choice_of_the_values_it_varies_a_row_a_run() {
    let env = Env::start();
    ingest(&env.data_root());
    let plane = DataPlane::new(&env.data_root());
    let mut more = plane.ingest().unwrap();
    more.add_fx_bars("USD_JPY", &wandering_fx_bars(1_500))
        .unwrap();
    more.publish().unwrap();
    let run = |query: Value| env.call("POST", "/api/qql/run", Some(json!({"query": query})));
    let (status, swept) = run(vary_query(&[5, 8], &[20, 30, 40]));
    assert_eq!(status, 200, "{swept}");
    assert_eq!(swept["kind"], "fx_trial_vary");
    assert_eq!(swept["total_runs"], 6);
    let columns = swept["runs"]["columns"].as_array().unwrap();
    assert_eq!(columns[0], "n");
    assert_eq!(columns[1], "k");
    assert_eq!(columns[2], "trades");
    let rows = swept["runs"]["rows"].as_array().unwrap();
    // The later name turns faster.
    assert_eq!(rows[1][0], 5);
    assert_eq!(rows[1][1], 30);
    assert_eq!(rows[5][0], 8);
    assert_eq!(rows[5][1], 40);
    // A run's row is what the trial with those values says.
    let mut one = vary_query(&[5, 8], &[20, 30]);
    one["kind"] = json!("fx_trial");
    one.as_object_mut().unwrap().remove("vary");
    one["let"]["fast"] = json!("ema(m.close, 8, start=first)");
    one["let"]["slow"] = json!("ema(m.close, 40, start=first)");
    let (status, alone) = run(one);
    assert_eq!(status, 200, "{alone}");
    let all = &alone["summary"]["all"];
    assert!(all["trades"].as_u64().unwrap() > 0, "{alone}");
    for (n, key) in ["trades", "wins", "losses", "win_rate", "sum_return"]
        .iter()
        .enumerate()
    {
        assert_eq!(rows[5][2 + n], all[*key], "{key}");
    }
    assert_eq!(rows[5][8], all["sum_pips"]);
    // A period that begins late in the bars: each row is still the trial's own (the runs
    // are worked out from the period on; the trial over every bar).
    let mut late = vary_query(&[5, 8], &[20, 30]);
    late["from"] = json!("2024-03-19");
    let (status, late_swept) = run(late.clone());
    assert_eq!(status, 200, "{late_swept}");
    late["kind"] = json!("fx_trial");
    late.as_object_mut().unwrap().remove("vary");
    late["let"]["fast"] = json!("ema(m.close, 5, start=first)");
    late["let"]["slow"] = json!("ema(m.close, 30, start=first)");
    let (status, late_alone) = run(late);
    assert_eq!(status, 200, "{late_alone}");
    let all = &late_alone["summary"]["all"];
    assert!(all["trades"].as_u64().unwrap() > 0, "{late_alone}");
    for (n, key) in [
        "trades",
        "wins",
        "losses",
        "win_rate",
        "sum_return",
        "mean_return",
        "sum_pips",
        "mean_pips",
        "gross_profit",
        "gross_loss",
        "profit_factor",
        "mean_bars",
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(late_swept["runs"]["rows"][1][2 + n], all[*key], "{key}");
    }
    // A width is varied by a name alone in its place.
    let mut widths = vary_query(&[5, 8], &[20, 30]);
    widths["long"]["stop_loss"] = json!("w");
    widths["vary"] = json!([{"name": "w", "values": [0.0005, 0.002]}, {"name": "n", "values": [5, 8]}, {"name": "k", "values": [20, 30]}]);
    let (status, by_width) = run(widths);
    assert_eq!(status, 200, "{by_width}");
    assert_eq!(by_width["total_runs"], 8);
    assert_eq!(
        by_width["runs"]["rows"][7],
        swept_row(&swept, 8, 30),
        "the written width"
    );
    // The order of the values is the order of the rows, and another order is another query.
    let (_, turned) = run(vary_query(&[8, 5], &[20, 30, 40]));
    assert_ne!(turned["query_id"], swept["query_id"]);
    assert_eq!(turned["runs"]["rows"][0][0], 8);
    // Kept in the history as one run, and read again.
    let kept = env.ok(
        "GET",
        &format!("/api/qql/runs/{}", swept["run_id"].as_str().unwrap()),
        None,
    );
    assert_eq!(kept["query"]["kind"], "fx_trial_vary", "{kept}");
    for (change, code) in [
        (json!({"limit": 10}), "QQL_INVALID_QUERY"),
        (json!({"strategy": {"id": "s1"}}), "QQL_INVALID_QUERY"),
        (json!({"vary": []}), "QQL_INVALID_QUERY"),
        (
            json!({"vary": [{"name": "nothing", "values": [1, 2]}, {"name": "n", "values": [5, 8]}, {"name": "k", "values": [20, 30]}]}),
            "QQL_INVALID_QUERY",
        ),
        (
            json!({"vary": [{"name": "n", "values": [5, 5]}, {"name": "k", "values": [20, 30]}]}),
            "QQL_INVALID_QUERY",
        ),
        (
            json!({"vary": [{"name": "fast", "values": [5, 6]}]}),
            "QQL_INVALID_QUERY",
        ),
        (
            json!({"vary": [
                {"name": "n", "values": (1..=101).collect::<Vec<u32>>()},
                {"name": "k", "values": (102..=202).collect::<Vec<u32>>()},
            ]}),
            "QQL_TOO_LARGE",
        ),
    ] {
        let mut query = vary_query(&[5, 8], &[20, 30]);
        for (key, value) in change.as_object().unwrap() {
            query[key] = value.clone();
        }
        let (status, refused) = run(query);
        assert_eq!(status, 400, "{change} {refused}");
        assert_eq!(refused["error"]["code"], code, "{change}");
    }
}

/// The time of 500 runs over 4,096 bars (the shape of a published Pine engine's benchmark),
/// over 250 (what a run costs before its bars), and over a year of minutes in three frames.
/// `cargo nextest run --release -p qrp-cli --run-ignored only -E 'test(five_hundred)' --no-capture`
#[test]
#[ignore = "a measurement, not a check"]
fn five_hundred_runs_over_four_thousand_bars_are_timed() {
    for (bars, frame, to) in [
        (4_096, "m1", "2024-03-22"),
        (250, "m1", "2024-03-22"),
        (370_000, "m1", "2025-03-18"),
        (370_000, "m15", "2025-03-18"),
        (370_000, "h1", "2025-03-18"),
        (1_140_000, "m1", "2026-05-18"),
        (1_140_000, "m15", "2026-05-18"),
    ] {
        let env = Env::start();
        ingest(&env.data_root());
        let plane = DataPlane::new(&env.data_root());
        let mut more = plane.ingest().unwrap();
        more.add_fx_bars("USD_JPY", &wandering_fx_bars(bars))
            .unwrap();
        more.publish().unwrap();
        let fast: Vec<u32> = (3..23).collect();
        let slow: Vec<u32> = (30..55).collect();
        for round in 0..2 {
            let began = std::time::Instant::now();
            let mut query = vary_query(&fast, &slow);
            // Another query each round: nothing is read back from the history.
            query["slippage_bps"] = json!(round);
            query["frame"] = json!(frame);
            query["to"] = json!(to);
            if bars > 1_000_000 {
                // The last three days of a long history.
                query["from"] = json!("2026-05-15");
            }
            let (status, swept) = env.call("POST", "/api/qql/run", Some(json!({"query": query})));
            assert_eq!(status, 200, "{swept}");
            assert_eq!(swept["total_runs"], 500);
            eprintln!(
                "fx_trial_vary 500 runs x {bars} bars: {:?}",
                began.elapsed()
            );
        }
    }
}

/// `exit_return` of a saved Strategy goes through the real resolver
/// (`strategies::portfolio_definition`): a script with stages after the first (`exit2`) is
/// refused whether it is named by id and version or written in the query, and a script of one
/// stage is not (the refusal is of the stages, not of the Strategy).
#[test]
fn an_exit_return_of_a_script_with_stages_is_refused_through_the_saved_strategies() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let head = "import primary jquants.equity.daily as s\nentry()\nexit(s.close < 0)\n";
    let one_stage = format!("{head}exit1(s.close > position.entry_price * 1.05)\n");
    let staged = format!("{one_stage}exit2(s.close > position.entry_price * 1.2, ratio = 0.25)\n");
    let save = |name: &str, script: &str| -> String {
        let saved = env.ok(
            "POST",
            "/api/strategies",
            Some(json!({
                "name": name, "description": name, "script": script, "human_confirmed": true,
            })),
        );
        saved["strategy_id"].as_str().unwrap().to_owned()
    };
    let (staged_id, plain_id) = (save("段あり", &staged), save("段なし", &one_stage));
    let query = |strategy: Value| {
        json!({"query": {
            "kind": "search",
            "period": {"from": sessions[5].to_string(), "to": sessions[8].to_string()},
            "where": "s.volume >= 0",
            "exits": {"x": {"strategy": strategy, "horizon": 10}},
            "measure": {"r": "exit_return(x)"},
            "agg": {"n": "count()", "r": "mean(r)"},
        }})
    };
    for strategy in [
        json!({"id": staged_id, "version": 1}),
        json!({"definition": {"script": staged}}),
    ] {
        let (status, refused) = env.call("POST", "/api/qql/run", Some(query(strategy)));
        assert_eq!(status, 400, "{refused}");
        assert_eq!(refused["error"]["code"], "QQL_INVALID_QUERY", "{refused}");
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains("exit2〜exit4"),
            "{refused}"
        );
    }
    for strategy in [
        json!({"id": plain_id, "version": 1}),
        json!({"definition": {"script": one_stage}}),
    ] {
        let (status, run) = env.call("POST", "/api/qql/run", Some(query(strategy)));
        assert_eq!(status, 200, "{run}");
    }
}

/// An Exit whose terms the market alone decides, beside the `exit_held` (旧Issue 1692): the day
/// loop stopped on `evaluated with the root` the first day an instrument was held. Every way a
/// run is made goes to the end, and `exit_return` of the same Strategy is what the same Exit
/// written without a `|` of neighbouring terms of the market gives.
#[test]
fn an_exit_held_that_reads_no_position_runs_every_way_a_run_is_made() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let (from, to) = (
        sessions[20].to_string(),
        sessions[sessions.len() - 1].to_string(),
    );
    let script = |exit: &str, held: &str| {
        format!(
            "import primary jquants.equity.daily as s\nentry()\nexit({exit})\nexit_held({held})\n"
        )
    };
    let form = script(
        "s.close < 0",
        "s.close > 1000 | s.volume > 100000 | position.bars_held >= 3",
    );
    let plain = script("s.close < 0", "s.close > 1000 | s.volume > 100000");
    let reference = script(
        "s.close < 0",
        "!(!(s.close > 1000) & !(s.volume > 100000)) | position.bars_held >= 3",
    );
    // Preview and a sweep: every stream ends without an error.
    let run = json!({"definition": {"script": form}, "from": from, "to": to,
                     "initial_cash": "1000000", "commission_rate": 0.0, "slippage_bps": 0});
    let ended = |events: &[Value]| {
        assert!(events.iter().all(|e| e["event"] != "error"), "{events:?}");
        assert!(events.iter().any(|e| e["event"] == "day"), "{events:?}");
    };
    ended(&env.preview(run.clone()));
    let mut sweep = run.clone();
    sweep["parameter_sets"] = json!([{}, {}]);
    let events = env.preview(sweep);
    ended(&events);
    assert!(events.iter().any(|e| e["set"] == 1), "{events:?}");
    // A Paper Trading and an operation, made and advanced to the last day.
    let saved = env.ok(
        "POST",
        "/api/strategies",
        Some(json!({"name": "形", "description": "形", "script": form, "human_confirmed": true})),
    );
    let paper = env.ok(
        "POST",
        "/api/tradings",
        Some(
            json!({"strategy_id": saved["strategy_id"], "version": saved["version"],
                    "parameters": {}, "from": from, "initial_cash": "1000000",
                    "commission_rate": 0.0, "slippage_bps": 0, "human_confirmed": true}),
        ),
    );
    assert!(!paper["journal"].as_array().unwrap().is_empty(), "{paper}");
    let operation = env.ok(
        "POST",
        "/api/operations",
        Some(
            json!({"strategy_id": saved["strategy_id"], "version": saved["version"],
                    "parameters": {}, "from": from,
                    "account": {"kind": "virtual", "initial_cash": "1000000"},
                    "budget_jpy": "1000000", "reinvest": true, "priority": 1,
                    "commission_rate": 0.0, "slippage_bps": 0, "human_confirmed": true}),
        ),
    );
    assert!(operation["book"]["day"].is_string(), "{operation}");
    // `exit_return` of the saved Strategy and of the same Exit written without the `|` of
    // neighbouring terms of the market: the same rows.
    let returns = |script: &str| {
        let (status, answer) = env.call(
            "POST",
            "/api/qql/run",
            Some(json!({"query": {
                "kind": "search",
                "period": {"from": sessions[3].to_string(), "to": sessions[30].to_string()},
                "where": "s.volume >= 0",
                "exits": {"x": {"strategy": {"definition": {"script": script}}, "horizon": 10}},
                "measure": {"r": "exit_return(x)", "st": "exit_state(x)"},
                "agg": {"n": "count()", "r": "mean(r)", "st": "mean(st)"},
            }})),
        );
        assert_eq!(status, 200, "{answer}");
        answer["rows"].clone()
    };
    assert_eq!(returns(&form), returns(&reference));
    assert_eq!(
        returns(&plain),
        returns(&script(
            "s.close < 0",
            "!(!(s.close > 1000) & !(s.volume > 100000))"
        ))
    );
    let _ = (paper, operation);
}

/// A Strategy that reads a series a provider declared (`import alt`) is kept shut where the
/// expression is read in a handed-out build (docs/spec/runtime.md 1.11, `alt-series`): a saved
/// version called by its id, an operation tied to it and the nightly computation of the derived
/// states are refused with the compile's reason (`DSL_FEATURE_SHUT`), the one Strategy and no
/// other. A build that is not handed out, and a home that opens the feature, run it as any.
/// (`cargo test -p qrp-cli --test strategy_api alt_series`, with and without
/// `--features handed-out`.)
#[test]
fn alt_series_is_refused_where_the_expression_is_read_in_a_handed_out_build() {
    let handed_out = cfg!(feature = "handed-out");
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let (from, to) = (
        sessions[20].to_string(),
        sessions[sessions.len() - 1].to_string(),
    );
    let open = env.dir.path().join("home/open-features");
    let restart = || {
        env.qrp(&["stop"]);
        env.qrp(&["start"]);
    };
    // The one that reads a series is saved while the home opens the feature (what a request's
    // text shows is refused at the door, and that is not what this is about); the other is the
    // ordinary one.
    if handed_out {
        fs::write(&open, "alt-series\n").unwrap();
        restart();
    }
    let save = |name: &str, declarations: &str, entry: &str| {
        let mut body = definition();
        body["name"] = json!(name);
        body["declarations"] = json!(declarations);
        body["entry"] = json!(entry);
        body["human_confirmed"] = json!(true);
        env.ok("POST", "/api/strategies", Some(body))
    };
    let alt = save(
        "reads a series",
        "import primary jquants.equity.daily as s\nimport alt mock.visits.v1 key X max_age none as f",
        "if(s.close > 0, digital_score(f.n, 100, 100000), 0)",
    );
    let plain = save("plain", DECLARATIONS, ENTRY);
    if handed_out {
        fs::remove_file(&open).unwrap();
        restart();
    }
    let by_id = |saved: &Value| {
        env.call(
            "POST",
            "/api/qql/run",
            Some(json!({"query": {
                "kind": "instruments",
                "strategy": {"id": saved["strategy_id"], "version": saved["version"]},
                "parameters": saved["parameters"].clone(),
                "period": {"from": from, "to": to},
                "commission_rate": 0.0,
                "slippage_bps": 0.0,
            }})),
        )
    };
    let tie = |saved: &Value| {
        env.ok(
            "PUT",
            "/api/setup/settings",
            Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
        );
        env.call(
            "POST",
            "/api/operations",
            Some(json!({
                "strategy_id": saved["strategy_id"], "version": saved["version"],
                "parameters": saved["parameters"].clone(), "from": from,
                "account": {"kind": "virtual", "initial_cash": "1000000"},
                "commission_rate": 0.0, "slippage_bps": 10.0,
                "target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1,
                "budget_follows_cash": false, "follow": false, "human_confirmed": true,
            })),
        )
    };
    let shut = |(status, body): &(u16, Value)| {
        (*status >= 400) && body.to_string().contains("DSL_FEATURE_SHUT")
    };
    // 1. A saved version called by its id: the compile refuses it.
    let called = by_id(&alt);
    assert_eq!(shut(&called), handed_out, "{called:?}");
    // 2. An operation tied to it: refused where the feature is shut (the compile's reason), and
    //    made elsewhere (its journal says which series each advance read, 旧番号 1820).
    let tied = tie(&alt);
    let listed = env.ok("GET", "/api/operations", None);
    if handed_out {
        assert!(shut(&tied), "{tied:?}");
        assert_eq!(listed["operations"], json!([]), "{listed}");
    } else {
        assert!(tied.0 < 300, "{tied:?}");
        assert_eq!(
            listed["operations"].as_array().map(Vec::len),
            Some(1),
            "{listed}"
        );
    }
    // The other Strategy is not stopped: it runs and an operation is tied to it.
    let ordinary = by_id(&plain);
    assert_eq!(ordinary.0, 200, "{ordinary:?}");
    assert!(!shut(&tie(&plain)));
    // 3. The nightly computation of the derived states: the one is refused with the reason,
    //    the other is built.
    let night = env.qrp(&["build-derived-store"]);
    assert_eq!(night.contains("DSL_FEATURE_SHUT"), handed_out, "{night}");
    let report: Value = serde_json::from_str(night.trim()).unwrap();
    assert!(
        report["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"]
                .as_str()
                .is_some_and(|n| n.starts_with(plain["strategy_id"].as_str().unwrap()))),
        "{night}"
    );
    // The home that opens the feature runs it again (the series is not there: the evaluation
    // says so, with its own reason, not the refusal).
    if handed_out {
        fs::write(&open, "alt-series\n").unwrap();
        restart();
        let opened = by_id(&alt);
        assert!(!shut(&opened), "{opened:?}");
    }
}

/// A run of a Strategy that reads a series a provider declared says what it read (旧番号 1502 G5):
/// the answer, the history line and the page's held result carry `data_series` with the rows
/// the relation held in the run's view, the latest receipt and a fingerprint of its files; a
/// row received afterwards changes them and not the digest of a result it did not change; a
/// query that reads none has no such key (its record is as it was).
#[test]
fn a_run_that_reads_a_declared_series_says_what_it_read() {
    use qrp_data::{
        Availability, Declaration, DeclaredField, DeclaredRow, FieldKind, FieldValue, PeriodKind,
    };
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let (from, to) = (
        sessions[20].to_string(),
        sessions[sessions.len() - 1].to_string(),
    );
    // A handed-out build shuts the feature (`alt-series`) unless the home opens it; this is
    // about what the record says of a run that reads a series, so the home opens it here.
    if cfg!(feature = "handed-out") {
        fs::write(env.dir.path().join("home/open-features"), "alt-series\n").unwrap();
        env.qrp(&["stop"]);
        env.qrp(&["start"]);
    }
    let declaration = |entity: &str| Declaration {
        provider: "mock".to_owned(),
        dataset: "visits".to_owned(),
        schema_version: 1,
        entity: entity.to_owned(),
        period: PeriodKind::Date,
        fields: vec![DeclaredField {
            name: "n".to_owned(),
            kind: FieldKind::Integer,
            unit: None,
        }],
        availability: Availability::Instant,
        sealed: false,
    };
    let day = i64::from(sessions[5].0);
    let row = |entity: &str, value: i64, batch: u64| {
        let at = (day + 1) * 86_400_000_000 + 8 * 3_600_000_000;
        DeclaredRow {
            entity: entity.to_owned(),
            period: day,
            period_end: None,
            published_at: Some(at),
            fetched_at: at + batch as i64,
            batch,
            usable_from: Some(at),
            fields: vec![Some(FieldValue::Integer(value))],
        }
    };
    let publish = |rows: Vec<DeclaredRow>| {
        let plane = DataPlane::new(&env.data_root());
        let mut ingest = plane.ingest().unwrap();
        ingest.add_declared(&declaration("custom"), rows).unwrap();
        ingest.publish().unwrap();
    };
    publish(vec![row("X", 5, 1)]);
    let mut save = definition();
    save["name"] = json!("reads a series");
    save["declarations"] = json!(
        "import primary jquants.equity.daily as s\nimport alt mock.visits.v1 key X max_age none as f"
    );
    save["entry"] = json!("if(s.close > 0, digital_score(f.n, 1, 10), 0)");
    save["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(save));
    let query = |strategy: Value| {
        json!({"query": {"kind": "instruments", "strategy": strategy,
            "period": {"from": from, "to": to}, "commission_rate": 0.0, "slippage_bps": 0.0}})
    };
    let by_id = query(json!({"id": saved["strategy_id"], "version": saved["version"]}));
    let first = env.ok("POST", "/api/qql/run", Some(by_id.clone()));
    let series = first["data_series"].as_array().unwrap();
    assert_eq!(series.len(), 1, "{first}");
    assert_eq!(series[0]["relation"], "mock.visits.v1");
    assert_eq!(series[0]["read"], json!({"key": "X"}));
    assert_eq!(
        (series[0]["held"].clone(), series[0]["rows"].clone()),
        (json!(true), json!(1))
    );
    // The line says it has no limit on the age of the row, so no days are counted stale.
    assert_eq!(series[0]["max_age"], "none");
    assert!(series[0].get("stale_days").is_none(), "{first}");
    // The page of the run reads the held result, which says the same.
    let page = env.ok(
        "GET",
        &format!("/api/qql/runs/{}", first["run_id"].as_str().unwrap()),
        None,
    );
    assert_eq!(page["data_series"], first["data_series"], "{page}");
    // What the history keeps of the run is the same.
    let history = fs::read_to_string(env.data_root().join("qql/history.jsonl")).unwrap();
    let line: Value = serde_json::from_str(history.lines().last().unwrap()).unwrap();
    assert_eq!(line["data_series"], first["data_series"]);
    // A row of another entity changes what was held and not the result.
    publish(vec![row("Y", 7, 2)]);
    let second = env.ok("POST", "/api/qql/run", Some(by_id.clone()));
    let after = &second["data_series"][0];
    assert_eq!(after["rows"], 2);
    assert_ne!(after["fingerprint"], series[0]["fingerprint"]);
    assert_eq!(after["last_batch"], 2);
    assert_eq!(second["result_digest"], first["result_digest"]);
    assert!(second["view"]["number"].as_u64() > first["view"]["number"].as_u64());
    // What the record says of the times of the rows (counted from the rows' columns, nothing
    // stored; no value a run reads depends on it): this fixture's rows are received a
    // microsecond after they are readable, each states its publication, and none is read after
    // the day of its decision.
    assert_eq!(after["rows_readable_before_received"], 2, "{after}");
    assert_eq!(after["rows_with_published_at"], 2);
    assert_eq!(after["days_read_from_rows_received_later"], 0);
    // The same series with a limit of a day on the age of the row says how many days the limit
    // left without a value: the sessions two or more days after the period of the one row.
    let mut limited = definition();
    limited["name"] = json!("reads a series, a day old at most");
    limited["declarations"] = json!(
        "import primary jquants.equity.daily as s\nimport alt mock.visits.v1 key X max_age 1d as f"
    );
    limited["entry"] = json!("if(s.close > 0, digital_score(f.n, 1, 10), 0)");
    limited["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(limited));
    let third = env.ok(
        "POST",
        "/api/qql/run",
        Some(query(
            json!({"id": saved["strategy_id"], "version": saved["version"]}),
        )),
    );
    let entry = &third["data_series"][0];
    assert_eq!(entry["max_age"], "1d");
    let day = i64::from(sessions[5].0);
    let expected = sessions
        .iter()
        .filter(|session| i64::from(session.0) > day + 1)
        .count();
    assert_eq!(entry["stale_days"], expected, "{third}");
    // A query that reads none has none: not in its answer, not in its history line.
    let plain = env.ok(
        "POST",
        "/api/qql/run",
        Some(query(json!({"definition": definition()}))),
    );
    assert!(plain.get("data_series").is_none(), "{plain}");
    let history = fs::read_to_string(env.data_root().join("qql/history.jsonl")).unwrap();
    let line: Value = serde_json::from_str(history.lines().last().unwrap()).unwrap();
    assert!(line.get("data_series").is_none(), "{line}");

    // A row of an earlier period, received late and read from its publication (the past), is the
    // value of the sessions before the later period was readable. The record counts the row
    // and those days; the result of the run, its digest and its query are what they were, and the
    // view is of the format it was.
    let old = i64::from(sessions[3].0);
    let mut past = row("X", 3, 3);
    past.period = old;
    past.published_at = Some((old + 1) * 86_400_000_000 + 8 * 3_600_000_000);
    past.usable_from = past.published_at;
    past.fetched_at = (day + 20) * 86_400_000_000;
    publish(vec![past]);
    let third_run = env.ok("POST", "/api/qql/run", Some(by_id));
    let counted = &third_run["data_series"][0];
    assert_eq!(counted["rows"], 3, "{counted}");
    assert_eq!(counted["rows_readable_before_received"], 3, "{counted}");
    assert!(
        counted["days_read_from_rows_received_later"]
            .as_u64()
            .unwrap()
            >= 1,
        "{counted}"
    );
    assert_eq!(third_run["result_digest"], second["result_digest"]);
    assert_eq!(third_run["query_id"], second["query_id"]);
    assert_eq!(third_run["view"]["format"], second["view"]["format"]);
}

/// A correction of the latest period of a series a Strategy reads (旧番号 1502): a run that ends before
/// the correction was readable is the same after it came (the answer, the digest of its result,
/// what it says it read except that the relation holds one row more), and a run that goes on past
/// it differs from the same run before it came, from the day the correction was readable on.
/// Through the HTTP entrance (`POST /api/qql/run`); made-up values only.
#[test]
fn a_correction_of_the_latest_period_changes_the_result_from_its_day_and_no_run_before_it() {
    use qrp_data::{
        Availability, Declaration, DeclaredField, DeclaredRow, FieldKind, FieldValue, PeriodKind,
    };
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let last = sessions[sessions.len() - 1].to_string();
    let early = sessions[20].to_string();
    // The run that stops before the correction is readable, and the one that goes past it.
    let corrected_on = sessions.len() - 8;
    if cfg!(feature = "handed-out") {
        fs::write(env.dir.path().join("home/open-features"), "alt-series\n").unwrap();
        env.qrp(&["stop"]);
        env.qrp(&["start"]);
    }
    let declaration = Declaration {
        provider: "mock".to_owned(),
        dataset: "visits".to_owned(),
        schema_version: 1,
        entity: "custom".to_owned(),
        period: PeriodKind::Date,
        fields: vec![DeclaredField {
            name: "n".to_owned(),
            kind: FieldKind::Integer,
            unit: None,
        }],
        availability: Availability::Instant,
        sealed: false,
    };
    // The period of the one row is a session before the early run ends, so that the early run
    // reads it; the correction of that period is readable from the evening of `corrected_on`.
    let period = i64::from(sessions[5].0);
    let row = |value: i64, readable_day: i64, batch: u64| {
        let at = readable_day * 86_400_000_000 + 8 * 3_600_000_000;
        DeclaredRow {
            entity: "X".to_owned(),
            period,
            period_end: None,
            published_at: Some(at),
            fetched_at: at + batch as i64,
            batch,
            usable_from: Some(at),
            fields: vec![Some(FieldValue::Integer(value))],
        }
    };
    let publish = |rows: Vec<DeclaredRow>| {
        let plane = DataPlane::new(&env.data_root());
        let mut ingest = plane.ingest().unwrap();
        ingest.add_declared(&declaration, rows).unwrap();
        ingest.publish().unwrap();
    };
    publish(vec![row(1, period + 1, 1)]);
    let mut save = definition();
    save["name"] = json!("reads a series that is corrected");
    save["declarations"] = json!(
        "import primary jquants.equity.daily as s\nimport alt mock.visits.v1 key X max_age none as f"
    );
    save["entry"] = json!("if(s.close > 0, clip(f.n / 10, 0, 1), 0)");
    save["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(save));
    let run = |to: &str| {
        env.ok(
            "POST",
            "/api/qql/run",
            Some(json!({"query": {"kind": "instruments",
                "strategy": {"id": saved["strategy_id"], "version": saved["version"]},
                "period": {"from": sessions[6].to_string(), "to": to},
                "commission_rate": 0.0, "slippage_bps": 0.0}})),
        )
    };
    let (early_before, whole_before) = (run(&early), run(&last));
    // The value of 9 is told on the day `corrected_on` (a session near the end).
    publish(vec![row(10, i64::from(sessions[corrected_on].0), 2)]);
    let (early_after, whole_after) = (run(&early), run(&last));

    // A run that ended before the correction was readable is the one it was.
    assert_eq!(
        early_after["result_digest"], early_before["result_digest"],
        "a correction not yet readable changed the early run"
    );
    assert_eq!(early_after["query_id"], early_before["query_id"]);
    assert_eq!(early_after["data_series"][0]["rows"], 2);
    assert_eq!(early_before["data_series"][0]["rows"], 1);
    // The run that goes past it is not: the later days read the corrected value.
    assert_ne!(
        whole_after["result_digest"], whole_before["result_digest"],
        "the correction changed no day"
    );
    // The value of 1 buys nothing (a score of 0.1 under the threshold 0.4); 10 does.
    assert_eq!(whole_before["trades"]["total"], 0);
    assert!(whole_after["trades"]["total"].as_u64().unwrap() > 0);
    // The run says what it read: one row more, a later receipt, another fingerprint.
    assert_eq!(whole_before["data_series"][0]["rows"], 1);
    assert_eq!(whole_after["data_series"][0]["rows"], 2);
    assert_eq!(whole_after["data_series"][0]["last_batch"], 2);
    assert_ne!(
        whole_after["data_series"][0]["fingerprint"],
        whole_before["data_series"][0]["fingerprint"]
    );
    // And the early run, run once more now, still reads from the same rows' first reading.
    assert_eq!(run(&early)["result_digest"], early_before["result_digest"]);
}
