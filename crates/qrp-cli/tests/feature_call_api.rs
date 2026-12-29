//! The Strategy HTTP API end to end: a dist (binary and a stand-in built screen) is
//! installed into a temporary `QRP_HOME` and started; a small Data Plane is ingested into
//! its data root through `qrp-data`, as the Worker's fetch would. The streamed Preview is
//! compared with the `qrp-strategy` library run on the same Data Plane.

//! Calling saved Features from the Strategy DSL end to end: a Feature saved through the
//! HTTP API is called by its name from a Strategy; the Strategy is analyzed, saved as
//! written and previewed, and its Preview is that of the hand-written (expanded) formula.

#[path = "common/consent.rs"]
mod consent;

use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use qrp_data::{DataPlane, Date};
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

    /// Sends a request as the screen does; the open connection.
    fn send(&self, method: &str, path: &str, body: Option<Value>) -> TcpStream {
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

const FEATURE: &str = "$Period:14
input primary c: equity_bar
100 - 100 / (1 + wilder_mean(clip(difference(c.close), 0, 100000), $Period, start=\"2024-01-02T00:00:00Z\")
  / wilder_mean(clip(-difference(c.close), 0, 100000), $Period, start=\"2024-01-02T00:00:00Z\"))";

/// The RSI of `alias` over `period`, as written by hand.
fn hand_written(alias: &str, period: &str) -> String {
    format!(
        "100 - 100 / (1 + wilder_mean(clip(difference({alias}.close), 0, 100000), {period}, start=\"2024-01-02T00:00:00Z\")
  / wilder_mean(clip(-difference({alias}.close), 0, 100000), {period}, start=\"2024-01-02T00:00:00Z\"))"
    )
}

fn feature_body(name: &str, source: &str) -> Value {
    json!({"name": name, "description": "Wilder RSI", "purpose": "逆張り",
           "source": source, "human_confirmed": true})
}

#[test]
fn a_saved_feature_is_called_by_name_and_runs_as_its_hand_written_formula() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let (from, to) = (
        sessions[20].to_string(),
        sessions[sessions.len() - 1].to_string(),
    );

    // The call name is the Feature's name: a builtin function's name or another Feature's
    // name is refused, and a new version of a Feature keeps its own name.
    env.refused(
        "POST",
        "/api/features",
        feature_body("rolling_mean", FEATURE),
        400,
        "FEATURE_NAME_TAKEN",
    );
    let created = env.ok("POST", "/api/features", Some(feature_body("rsi", FEATURE)));
    assert_eq!(created["version"], 1);
    env.refused(
        "POST",
        "/api/features",
        feature_body("rsi", FEATURE),
        400,
        "FEATURE_NAME_TAKEN",
    );
    // A name that is not an identifier is not callable and is not constrained.
    env.ok(
        "POST",
        "/api/features",
        Some(feature_body("RSI 14", FEATURE)),
    );

    // The Help lists the callable Features (a name that is not an identifier is not one).
    let help = env.ok("GET", "/api/features/help", None);
    let callable = help["features"].as_array().unwrap();
    assert_eq!(callable.len(), 1, "{help}");
    assert_eq!(callable[0]["name"], "rsi");
    assert_eq!(callable[0]["version"], 1);
    assert_eq!(callable[0]["inputs"][0]["alias"], "c");
    assert_eq!(callable[0]["parameters"][0]["name"], "Period");

    // The editor's analysis tells the calls and still outlines the written text.
    let called = json!({
        "declarations": "$p:14\nimport primary jquants.equity.daily as s",
        "entry": "linear_score(rsi(s, Period=$p), 0, 100)",
        "exit": "pct_change(s.close, 1) < -0.02",
        "entry_threshold": 0.4,
    });
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(called.clone()));
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert_eq!(analysis["calls"][0]["role"], "entry");
    assert_eq!(analysis["calls"][0]["name"], "rsi");
    assert_eq!(analysis["calls"][0]["version"], 1);
    assert_eq!(analysis["outlines"]["entry"]["label"], "linear_score");
    // The spans are in the script the screen sent.
    let script = script_form(called.clone())["script"]
        .as_str()
        .unwrap()
        .to_owned();
    let at = script[..script.find("linear_score(rsi(").unwrap()]
        .chars()
        .count();
    assert_eq!(analysis["outlines"]["entry"]["span"]["start"], at);
    assert_eq!(
        analysis["outlines"]["entry"]["span"]["end"],
        at + "linear_score(rsi(s, Period=$p), 0, 100)".chars().count()
    );

    // A script whose primary import names market divisions checks (also with the constant
    // Entry of a script without a Signal) and the analysis tells them.
    let restricted = json!({
        "script": "import primary jquants.equity.daily as s\nuniverse(market_in(111,112))\nentry(s.close > 1)\nexit(s.close < 1)\n",
    });
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(restricted));
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert_eq!(analysis["imports"][0]["markets"], json!([111, 112]));
    let plain = json!({"script": "import primary jquants.equity.daily as s\nentry(s.close > 1)\nexit(s.close < 1)\n"});
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(plain));
    assert_eq!(analysis["imports"][0]["markets"], json!(null));

    // An `@comment` line before a variable is told with the variable and is not part of what
    // the script means; a misplaced one is a diagnostic.
    let commented = json!({
        "script": "import primary jquants.equity.daily as s\n@comment \"出来高が急増した日\"\nspike = s.volume > 100\nentry(spike)\nexit(s.close < 1)\n",
    });
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(commented));
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert_eq!(analysis["variables"][0]["name"], "spike");
    assert_eq!(analysis["variables"][0]["comment"], "出来高が急増した日");
    let uncommented = json!({"script": "import primary jquants.equity.daily as s\nspike = s.volume > 100\nentry(spike)\nexit(s.close < 1)\n"});
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(uncommented));
    assert_eq!(analysis["variables"][0]["comment"], json!(null));
    let misplaced = json!({"script": "import primary jquants.equity.daily as s\n@comment \"x\"\nentry(s.close > 1)\nexit(s.close < 1)\n"});
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(misplaced));
    assert_eq!(
        analysis["diagnostics"][0]["code"], "STRATEGY_SCRIPT_ATTRIBUTE_TARGET",
        "{analysis}"
    );

    // A call that cannot be expanded is a diagnostic of its role, at the call.
    let mut unknown = called.clone();
    unknown["entry"] = json!("linear_score(rsi@7(s, Period=$p), 0, 100)");
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(unknown));
    let diagnostic = &analysis["diagnostics"][0];
    assert_eq!(diagnostic["role"], "entry");
    assert_eq!(diagnostic["code"], "DSL_FEATURE_NOT_FOUND", "{analysis}");
    let mut missing = called.clone();
    missing["entry"] = json!("linear_score(nothing(s), 0, 100)");
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(missing));
    assert_eq!(
        analysis["diagnostics"][0]["code"], "DSL_UNKNOWN_FUNCTION",
        "{analysis}"
    );

    // The Feature analysis tells the calls of a Feature too.
    let analysis = env.ok(
        "POST",
        "/api/features/analyze",
        Some(json!({"source": "input primary c: equity_bar\nrsi(c, Period=5) / 100"})),
    );
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert_eq!(analysis["calls"][0]["name"], "rsi");

    // The Strategy is saved as written (the call stays a call).
    let mut save = called.clone();
    save["name"] = json!("RSI呼び出し");
    save["human_confirmed"] = json!(true);
    let saved = env.ok("POST", "/api/strategies", Some(save));
    assert_eq!(saved["version"], 1);
    let listed = env.ok("GET", "/api/strategies", None);
    assert!(
        listed["strategies"][0]["versions"][0]["script"]
            .as_str()
            .unwrap()
            .contains("score = linear_score(rsi(s, Period=$p), 0, 100)")
    );

    // Its Preview is the Preview of the hand-written formula.
    env.ok(
        "PUT",
        "/api/setup/settings",
        Some(json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1})),
    );
    let preview = |entry: String| {
        let mut definition = called.clone();
        definition["entry"] = json!(entry);
        let events = env.preview(json!({
            "definition": definition, "parameters": {"p": 14}, "from": from, "to": to,
            "initial_cash": "1000000", "commission_rate": 0.001, "slippage_bps": 5, "target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1, "budget_follows_cash": false, "max_positions": 5}));
        events.last().unwrap().clone()
    };
    let by_call = preview("linear_score(rsi(s, Period=$p), 0, 100)".into());
    let by_hand = preview(format!("linear_score({}, 0, 100)", hand_written("s", "$p")));
    assert_eq!(by_call["event"], "complete", "{by_call}");
    assert!(
        by_call["counts"]["fills"].as_u64().unwrap() > 0,
        "{by_call}"
    );
    assert_eq!(by_call["counts"], by_hand["counts"]);
    assert_eq!(by_call["result"], by_hand["result"]);

    // A Paper trading of it advances through the same expansion.
    let paper = env.ok(
        "POST",
        "/api/tradings",
        Some(json!({
            "strategy_id": saved["strategy_id"], "version": saved["version"],
            "parameters": {"p": 14}, "from": from, "initial_cash": "1000000",
            "commission_rate": 0.001, "slippage_bps": 5, "human_confirmed": true, "target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1, "budget_follows_cash": false, "max_positions": 5})),
    );
    assert_eq!(
        paper["latest"]["result"]["equity_curve"],
        by_hand["result"]["equity_curve"]
    );
    assert_eq!(paper["latest"]["counts"], by_hand["counts"]);

    // The columns of an `instruments` trade list call it too (the values are the hand-written
    // formula's, on the decision day).
    let run_of = |columns: Value| {
        env.ok(
            "POST",
            "/api/qql/run",
            Some(json!({"query": {
                "kind": "instruments",
                "strategy": {"id": saved["strategy_id"], "version": saved["version"]},
                "parameters": {"p": 14},
                "period": {"from": from, "to": to},
                "commission_rate": 0.0,
                "slippage_bps": 0.0,
                "trade_list": {"limit": 10000, "columns": columns},
            }})),
        )
    };
    let rows_of = |columns: Value| {
        run_of(columns)["trade_list"]["rows"]
            .as_array()
            .unwrap()
            .clone()
    };
    let by_call = rows_of(json!({"r": "rsi(s, Period=14)"}));
    let by_hand = rows_of(json!({"r": hand_written("s", "14")}));
    assert!(!by_call.is_empty());
    assert!(by_call.iter().any(|row| row["columns"]["r"].is_number()));
    assert_eq!(by_call, by_hand);
    // The result tells the version the call resolved to (the query does not name one).
    let first_run = run_of(json!({"r": "rsi(s, Period=14)"}));
    assert_eq!(first_run["features"][0]["name"], "rsi");
    assert_eq!(first_run["features"][0]["version"], 1);
    assert_eq!(
        run_of(json!({"r": hand_written("s", "14")})).get("features"),
        None
    );

    // A new version of the Feature is what a call without a version reads; `name@1` is
    // still the first.
    let mut next = feature_body("rsi", &FEATURE.replace("$Period:14", "$Period:9"));
    next["feature_id"] = created["feature_id"].clone();
    assert_eq!(env.ok("POST", "/api/features", Some(next))["version"], 2);
    // The same query now reads version 2, and its result says so.
    assert_eq!(
        run_of(json!({"r": "rsi(s, Period=14)"}))["features"][0]["version"],
        2
    );
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(called.clone()));
    assert_eq!(analysis["calls"][0]["version"], 2);
    let mut pinned = called.clone();
    pinned["entry"] = json!("linear_score(rsi@1(s, Period=$p), 0, 100)");
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(pinned));
    assert_eq!(analysis["calls"][0]["version"], 1);

    // A QQL search calls it too; the result tells the version each call resolved to.
    let search = |expression: String| {
        json!({"query": {
            "kind": "search",
            "period": {"from": sessions[25].to_string(), "to": to},
            "let": {"r": expression},
            "measure": {"f": "fwd_return(3)"},
            "group_by": ["date", "code"],
            "agg": {"r": "mean(r)", "f": "mean(f)"},
            "limit": 1000,
        }})
    };
    let by_call = env.ok(
        "POST",
        "/api/qql/run",
        Some(search("rsi(s, Period=14)".into())),
    );
    let by_hand = env.ok(
        "POST",
        "/api/qql/run",
        Some(search(hand_written("s", "14"))),
    );
    assert!(!by_call["rows"].as_array().unwrap().is_empty(), "{by_call}");
    assert_eq!(by_call["columns"], by_hand["columns"]);
    assert_eq!(by_call["rows"], by_hand["rows"]);
    assert_eq!(by_call["features"][0]["name"], "rsi");
    assert_eq!(by_call["features"][0]["version"], 2);
    assert_eq!(by_hand.get("features"), None);
}

/// A saved run is read again over the Features of now (the history keeps the query, not the
/// formulas): while it is held in memory the page must say what the Features of now say, as it
/// does once it is no longer held.
#[test]
fn a_saved_feature_is_called_in_snapshot_and_track_lines() {
    let env = Env::start();
    let body = |name: &str, source: &str| {
        feature_body(name, &format!("input primary c: equity_bar\n{source}"))
    };
    env.ok(
        "POST",
        "/api/features",
        Some(body("stop97", "c.close * 0.97")),
    );
    env.ok(
        "POST",
        "/api/features",
        Some(body("up_day", "c.close > c.open")),
    );
    env.ok("POST", "/api/features", Some(body("shares", "c.volume")));
    let analyze = |declarations: &str, exit: &str| {
        let strategy = json!({
            "declarations": format!("import primary jquants.equity.daily as s\n{declarations}"),
            "entry": "linear_score(s.close, 0, 100000)",
            "exit": exit,
            "entry_threshold": 0.4,
        });
        let script = script_form(strategy.clone())["script"]
            .as_str()
            .unwrap()
            .to_owned();
        (
            env.ok("POST", "/api/strategies/analyze", Some(strategy)),
            script,
        )
    };

    let (analysis, _) = analyze(
        "snapshot stop = stop97(s)\ntrack low = min(stop97(s)) when up_day(s)",
        "s.close < position.snap.stop | s.close < position.track.low",
    );
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");

    // The expanded lines are longer than the written: the outlines still lie on the script.
    let (analysis, script) = analyze(
        "snapshot stop = stop97(s)\ntrack low = min(stop97(s)) when up_day(s)",
        "s.close < position.snap.stop | s.close < position.track.low",
    );
    let chars: Vec<char> = script.chars().collect();
    for (role, text) in [
        ("entry", "linear_score(s.close, 0, 100000)"),
        // The script writes an Exit's terms as arguments (these read the position: `exit_held`).
        (
            "exit_held",
            "s.close < position.snap.stop, s.close < position.track.low",
        ),
    ] {
        let span = &analysis["outlines"][role]["span"];
        let (start, end) = (
            span["start"].as_u64().unwrap() as usize,
            span["end"].as_u64().unwrap() as usize,
        );
        assert_eq!(chars[start..end].iter().collect::<String>(), text, "{role}");
    }

    // A diagnostic in an expanded line points at the expression as written in the script.
    let (analysis, script) = analyze(
        "snapshot stop = stop97(s)\nsnapshot size = shares(s)",
        "s.close < position.snap.stop | s.volume < position.snap.size",
    );
    let found = analysis["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "STRATEGY_SNAPSHOT_TYPE")
        .unwrap_or_else(|| panic!("{analysis}"));
    let chars: Vec<char> = script.chars().collect();
    let (start, end) = (
        found["span"]["start"].as_u64().unwrap() as usize,
        found["span"]["end"].as_u64().unwrap() as usize,
    );
    let text: String = chars[start..end].iter().collect();
    assert!(text.contains("shares(s)"), "{text:?} {analysis}");
}

#[test]
fn a_run_read_again_follows_the_saved_features_whether_or_not_it_is_held() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let to = sessions[sessions.len() - 1].to_string();
    let created = env.ok("POST", "/api/features", Some(feature_body("rsi", FEATURE)));
    let query = json!({"query": {
        "kind": "search",
        "period": {"from": sessions[25].to_string(), "to": to},
        "let": {"r": "rsi(s, Period=14)"},
        "measure": {"f": "fwd_return(3)"},
        "group_by": ["date", "code"],
        "agg": {"r": "mean(r)", "f": "mean(f)"},
        "limit": 1000,
    }});
    let first = env.ok("POST", "/api/qql/run", Some(query.clone()));
    let run = first["run_id"].as_str().unwrap().to_owned();
    let read = || env.ok("GET", &format!("/api/qql/runs/{run}"), None);
    assert_eq!(read()["result"]["rows"], first["rows"]);

    // A new version of the Feature: the same query reads a different formula.
    let mut next = feature_body("rsi", &format!("{FEATURE} + 1000"));
    next["feature_id"] = created["feature_id"].clone();
    assert_eq!(env.ok("POST", "/api/features", Some(next))["version"], 2);
    let fresh = env.ok("POST", "/api/qql/run", Some(query));
    assert_ne!(
        fresh["rows"], first["rows"],
        "the new version changes the rows"
    );
    assert_eq!(
        read()["result"]["rows"],
        fresh["rows"],
        "the run read again is the one of the Features of now"
    );
}

/// The indicator Features (RSI, RCI, CCI, ±DI, ADX, WaveTrend), as saved: the sources are the
/// ones `qrp-dsl`'s `indicators` test checks against the textbook definitions.
#[test]
fn the_indicator_features_are_saved_and_called_from_a_strategy() {
    let features: Vec<Value> = serde_json::from_str(include_str!(
        "../../qrp-dsl/tests/fixtures/indicator_features.json"
    ))
    .unwrap();
    let env = Env::start();
    for feature in &features {
        let mut body = feature.clone();
        body["human_confirmed"] = json!(true);
        let created = env.ok("POST", "/api/features", Some(body));
        assert_eq!(created["version"], 1, "{}", feature["name"]);
    }
    let help = env.ok("GET", "/api/features/help", None);
    let names: Vec<&str> = help["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    for feature in &features {
        let name = feature["name"].as_str().unwrap();
        assert!(names.contains(&name), "{name} is callable: {names:?}");
    }
    // All of them in one Strategy, by their names and the defaults of their parameters.
    let strategy = json!({
        "declarations": "import primary jquants.equity.daily as s",
        "entry": "if(adx(s) > 25 & plus_di(s) > minus_di(s) & cci(s, Period=20) < -100 & rci_100(s) < -80 & wt1(s) > wt2(s), linear_score(rsi(s), 0, 100), 0)",
        "exit": "rsi(s, Period=9) > 70",
        "entry_threshold": 0.4,
    });
    let analysis = env.ok("POST", "/api/strategies/analyze", Some(strategy));
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert_eq!(analysis["calls"].as_array().unwrap().len(), 9, "{analysis}");
}

const PART: &str = "$N:5\ninput primary s: equity_bar\nhigh = rolling_max(s.close, $N)\nbreakout = s.close >= high\nlow_stop = position.entry_price * 0.9\nexport breakout, high, low_stop\n";

#[test]
fn a_saved_part_is_used_from_a_strategy_script_and_listed_with_its_resolved_version() {
    let env = Env::start();
    ingest(&env.data_root());
    let body = |name: &str, source: &str| json!({"name": name, "description": "上抜け", "source": source, "human_confirmed": true});

    // The name is the part's: an identifier that is not a built-in function's.
    env.refused(
        "POST",
        "/api/parts",
        body("rolling_mean", PART),
        400,
        "PART_NAME_TAKEN",
    );
    env.refused(
        "POST",
        "/api/parts",
        body("a__b", PART),
        400,
        "INVALID_PART",
    );
    let mut unconfirmed = body("breakout", PART);
    unconfirmed["human_confirmed"] = json!(false);
    env.refused(
        "POST",
        "/api/parts",
        unconfirmed,
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
    );
    // A source that is not a part, or does not check, is refused with its own code.
    env.refused("POST", "/api/parts", body("x", "x = 1"), 400, "PART_INPUT");
    let wrong = "input primary s: equity_bar\ny = s.nofield\nexport y\n";
    env.refused(
        "POST",
        "/api/parts",
        body("x", wrong),
        400,
        "DSL_UNKNOWN_ASSET_FIELD",
    );

    let created = env.ok("POST", "/api/parts", Some(body("breakout", PART)));
    assert_eq!(created["version"], 1);
    let part_id = created["part_id"].as_str().unwrap().to_owned();
    env.refused(
        "POST",
        "/api/parts",
        body("breakout", PART),
        400,
        "PART_NAME_TAKEN",
    );
    let mut renamed = body("other", PART);
    renamed["part_id"] = json!(part_id);
    env.refused("POST", "/api/parts", renamed, 400, "PART_NAME_CHANGED");

    let analysis = env.ok("POST", "/api/parts/analyze", Some(json!({"source": PART})));
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert_eq!(analysis["exports"][2]["name"], "low_stop");
    assert_eq!(analysis["exports"][2]["reads_position"], true);
    assert_eq!(analysis["exports"][0]["parameters"], json!(["N"]));

    let listed = env.ok("GET", "/api/parts", None);
    assert_eq!(listed["parts"][0]["versions"][0]["name"], "breakout");
    assert_eq!(
        listed["parts"][0]["versions"][0]["exports"][0]["name"],
        "breakout"
    );

    // A script uses it; the analysis tells the part and the version it resolves to.
    let script = "$w: 4\nimport primary jquants.equity.daily as s\nuse breakout(s, N=$w) as bo\nentry(bo.breakout)\nexit_held(s.close < bo.low_stop)\n";
    let analysis = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": script})),
    );
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert_eq!(analysis["parts"][0]["name"], "breakout");
    assert_eq!(analysis["parts"][0]["prefix"], "bo");
    assert_eq!(analysis["parts"][0]["version"], json!(null));
    assert_eq!(analysis["parts"][0]["resolved_version"], 1);

    // The position-reading export in `exit` (not held-only) is told.
    let market_exit = "$w: 4\nimport primary jquants.equity.daily as s\nuse breakout(s, N=$w) as bo\nentry(bo.breakout)\nexit(s.close < bo.low_stop)\n";
    let analysis = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": market_exit})),
    );
    assert_eq!(
        analysis["diagnostics"][0]["code"], "STRATEGY_EXIT_READS_POSITION",
        "{analysis}"
    );

    // A new version is what an omitted version resolves to; `@1` stays; hiding skips it.
    let mut again = body("breakout", &PART.replace("0.9", "0.8"));
    again["part_id"] = json!(part_id);
    assert_eq!(env.ok("POST", "/api/parts", Some(again))["version"], 2);
    let analysis = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": script})),
    );
    assert_eq!(analysis["parts"][0]["resolved_version"], 2);
    let pinned = script.replace("use breakout(", "use breakout@1(");
    let analysis = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": pinned})),
    );
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert_eq!(analysis["parts"][0]["version"], 1);
    assert_eq!(analysis["parts"][0]["resolved_version"], 1);
    env.ok(
        "POST",
        &format!("/api/parts/{part_id}/versions/2/hide"),
        Some(json!({})),
    );
    let analysis = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": script})),
    );
    assert_eq!(analysis["parts"][0]["resolved_version"], 1);
    // A part that is not saved is told as a diagnostic.
    let missing = script.replace("use breakout(", "use nothing(");
    let analysis = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": missing})),
    );
    assert!(analysis["diagnostics"][0]["code"].is_string(), "{analysis}");
}

const SNAPSHOT_PART: &str = "$N:5\n$Keep:0.97\ninput primary s: equity_bar\nsnapshot base = rolling_min(s.adj_close, $N)\ncut = s.adj_close < position.snap.base * $Keep\nexport cut\n";

#[test]
fn a_part_that_declares_a_snapshot_is_checked_when_saved_and_used_from_a_script() {
    let env = Env::start();
    ingest(&env.data_root());
    let body = |name: &str, source: &str| json!({"name": name, "description": "", "source": source, "human_confirmed": true});

    // A snapshot the part does not declare, one with a unit a snapshot may not have, and one
    // that no export reads are told when the part is saved.
    let unknown = SNAPSHOT_PART.replace("position.snap.base", "position.snap.nope");
    env.refused(
        "POST",
        "/api/parts",
        body("floor", &unknown),
        400,
        "PART_SNAPSHOT",
    );
    let unused = SNAPSHOT_PART.to_string();
    let unused = unused.replace(
        "export cut",
        "other = position.bars_held >= 3\nexport other",
    );
    env.refused(
        "POST",
        "/api/parts",
        body("floor", &unused),
        400,
        "PART_SNAPSHOT_UNUSED",
    );
    let flag = SNAPSHOT_PART.replace("rolling_min(s.adj_close, $N)", "s.close > s.open");
    let analysis = env.ok("POST", "/api/parts/analyze", Some(json!({"source": flag})));
    assert!(
        analysis["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "STRATEGY_SNAPSHOT_TYPE"),
        "{analysis}"
    );

    let analysis = env.ok(
        "POST",
        "/api/parts/analyze",
        Some(json!({"source": SNAPSHOT_PART})),
    );
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert_eq!(analysis["exports"][0]["snapshots"], json!(["base"]));
    env.ok("POST", "/api/parts", Some(body("floor", SNAPSHOT_PART)));

    // A script uses it in `exit_held`; the Strategy declares the snapshot it brings.
    let script = "$w: 4\nimport primary jquants.equity.daily as s\nuse floor(s, N=$w) as fl\nentry(s.adj_close > lag(s.adj_close, 1))\nexit_held(fl.cut)\n";
    let analysis = env.ok(
        "POST",
        "/api/strategies/analyze",
        Some(json!({"script": script})),
    );
    assert_eq!(analysis["diagnostics"], json!([]), "{analysis}");
    assert_eq!(analysis["parts"][0]["name"], "floor");
}
