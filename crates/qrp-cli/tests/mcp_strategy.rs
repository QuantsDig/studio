//! The MCP Strategy exploration tools end to end (docs/spec/runtime.md §1.3): a dist is
//! installed into a temporary `QRP_HOME`, a small Data Plane is ingested into its data root
//! through `qrp-data`, and `quantsdig mcp` is driven over stdio. The tools use the running
//! Service's HTTP API; their summaries are compared with the API's own stream.

#[path = "common/consent.rs"]
mod consent;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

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
    /// An installed home (not started).
    fn install() -> Env {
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
        fs::write(dist.join("web/index.html"), "<!doctype html>").unwrap();
        env.qrp(&["install", dist.to_str().unwrap()]);
        env
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// Waits until the started Worker has sealed the plain Data Plane, which publishes a view:
    /// two answers are compared view and all only after it.
    fn sealed(&self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let log = fs::read_to_string(self.home().join("logs/service.log")).unwrap_or_default();
            if log.contains("sealed the paid relations of the Data Plane") {
                return;
            }
            assert!(Instant::now() < deadline, "{log}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn qrp(&self, args: &[&str]) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_quantsdig"))
            .args(args)
            .env("QRP_HOME", self.home())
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

    /// One HTTP request to the Service as the screen sends it: the status and the body.
    fn http(&self, method: &str, path: &str, body: Option<Value>) -> (u16, String) {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(120)))
            .unwrap();
        let body = body.map(|b| script_form(b).to_string()).unwrap_or_default();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.port,
            body.len()
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        (
            head.split(' ').nth(1).unwrap().parse().unwrap(),
            body.to_owned(),
        )
    }

    fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, text) = self.http(method, path, Some(body));
        assert_eq!(status, 200, "{method} {path}: {text}");
        serde_json::from_str(&text).unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = Command::new(env!("CARGO_BIN_EXE_quantsdig"))
            .arg("stop")
            .env("QRP_HOME", self.home())
            .output();
    }
}

/// A `quantsdig mcp` process driven over its stdin / stdout, one JSON-RPC message per line.
struct Mcp {
    child: Child,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Mcp {
    fn spawn(env: &Env) -> Mcp {
        let mut child = Command::new(env!("CARGO_BIN_EXE_quantsdig"))
            .arg("mcp")
            .env("QRP_HOME", env.home())
            .env("QRP_PORT", env.port.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Mcp {
            child,
            stdout,
            next_id: 0,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": script_form(params)})
        )
        .unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["id"], id, "{response}");
        response
    }

    /// Calls a tool: its result (`content`, `isError`).
    fn call(&mut self, name: &str, arguments: Value) -> Value {
        let response = self.request("tools/call", json!({"name": name, "arguments": arguments}));
        response["result"].clone()
    }

    /// A successful call's result: the JSON of its text, which is sent once.
    fn ok(&mut self, name: &str, arguments: Value) -> Value {
        let result = self.call(name, arguments);
        assert_eq!(result["isError"], false, "{name}: {result}");
        let text: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert!(result.get("structuredContent").is_none(), "{name}");
        text
    }

    /// A refused call's text.
    fn refused(&mut self, name: &str, arguments: Value) -> String {
        let result = self.call(name, arguments);
        assert_eq!(result["isError"], true, "{name}: {result}");
        result["content"][0]["text"].as_str().unwrap().to_owned()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

const CODES: [&str; 6] = ["72030", "67580", "99840", "83060", "94320", "40630"];

/// Weekday sessions of 2024-01-01..=2024-03-29; six instruments priced and classified every
/// session, with closes that rise and fall by several percent (as tests/strategy_api.rs).
fn ingest(data_root: &std::path::Path) -> Vec<Date> {
    ingest_with(data_root, |_, _, close| close)
}

/// [`ingest`] with the close of session `k` of instrument `i` made by `shape` from the
/// close the plain Data Plane has.
fn ingest_with(data_root: &std::path::Path, shape: impl Fn(usize, usize, f64) -> f64) -> Vec<Date> {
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
            let close = shape(
                k,
                i,
                1000.0 + (i * 100) as f64 + ((k * 7 + i * 3) % 11) as f64 * 10.0,
            );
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

const DECLARATIONS: &str = "$p:14\n$th:0.4\nimport primary jquants.equity.daily as s";
const ENTRY: &str = "linear_score(100 - 100 / (1 + wilder_mean(clip(difference(s.close), 0, 100000), $p, start=\"2024-01-02T00:00:00Z\")
  / wilder_mean(clip(-difference(s.close), 0, 100000), $p, start=\"2024-01-02T00:00:00Z\")), 0, 100)";
const EXIT: &str = "pct_change(s.close, 1) < -0.02";

fn definition() -> Value {
    json!({"declarations": DECLARATIONS, "entry": ENTRY, "exit": EXIT, "entry_threshold": "$th"})
}

#[test]
fn mcp_explores_strategy_parameters_through_the_service() {
    let env = Env::install();
    let sessions = ingest(&env.home().join("data"));
    let (from, to) = (
        sessions[20].to_string(),
        sessions[sessions.len() - 1].to_string(),
    );
    let mut mcp = Mcp::spawn(&env);
    let init = mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    // The first checks and the smallest starts come before any call (runtime.md §1.3).
    let instructions = init["result"]["instructions"].as_str().unwrap();
    for part in [
        "strategy_list",
        "qql_examples",
        "initial_cash",
        "step_sessions",
    ] {
        assert!(instructions.contains(part), "{instructions}");
    }

    // The tools say they only read; a Preview is not idempotent (a new preview_id).
    let list = mcp.request("tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    for name in [
        "strategy_list",
        "strategy_check",
        "strategy_preview",
        "strategy_details",
    ] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"], true, "{tool}");
        assert_eq!(tool["annotations"]["destructiveHint"], false, "{tool}");
        assert!(
            tool["description"]
                .as_str()
                .unwrap()
                .contains("Service is not running"),
            "{tool}"
        );
    }
    let preview_tool = tools
        .iter()
        .find(|t| t["name"] == "strategy_preview")
        .unwrap();
    assert_eq!(preview_tool["annotations"]["idempotentHint"], false);
    assert_eq!(
        preview_tool["inputSchema"]["properties"]["parameter_sets"]["maxItems"],
        20
    );
    // The definition's schema carries what an agent cannot guess: the fields, the
    // declaration syntax and the function table (round 9: no other tool lists them).
    let check_tool = tools
        .iter()
        .find(|t| t["name"] == "strategy_check")
        .unwrap();
    let definition_schema = &check_tool["inputSchema"]["properties"]["definition"];
    let described = definition_schema["description"].as_str().unwrap();
    for needle in [
        "adj_close",
        "rolling_mean(x, window)",
        "wilder_mean(x, period, start)",
        "pct_change(x, periods=1)",
        "clip(x, lower, upper)",
    ] {
        assert!(described.contains(needle), "{needle}: {described}");
    }
    assert!(
        definition_schema["properties"]["script"]["description"]
            .as_str()
            .unwrap()
            .contains("`$period:14` declares a parameter")
    );

    let conditions = json!({"from": from, "to": to, "initial_cash": "1000000",
                            "commission_rate": 0.001, "slippage_bps": 5,
                            "minimum_purchasable_lots": 1,
                            "target_gross_budget_jpy": 1_000_000,
                            "budget_follows_cash": false, "max_positions": null});
    let with = |extra: Value| {
        let mut args = conditions.clone();
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        args
    };

    // Wrong arguments name the bad key, before the Service is asked.
    let text = mcp.refused("strategy_list", json!({"all": true}));
    assert_eq!(
        text,
        "quantsdig: strategy_list takes strategy_id, version, brief; unexpected: all\n"
    );
    let text = mcp.refused("strategy_list", json!({"version": 1}));
    assert_eq!(
        text,
        "quantsdig: strategy_list: `version` is given with `strategy_id`\n"
    );
    let text = mcp.refused(
        "strategy_preview",
        with(json!({"definition": definition(), "params": {}})),
    );
    assert!(text.contains("unexpected: params"), "{text}");
    let mut no_cost = with(json!({"definition": definition(), "parameters": {}}));
    no_cost.as_object_mut().unwrap().remove("slippage_bps");
    let text = mcp.refused("strategy_preview", no_cost);
    assert!(text.contains("needs `slippage_bps`"), "{text}");
    // The minimum lots decide the result, so the call names them (the Settings' value is only
    // what the screen offers as the first value of its field).
    let mut no_lots = with(json!({"definition": definition(), "parameters": {}}));
    no_lots
        .as_object_mut()
        .unwrap()
        .remove("minimum_purchasable_lots");
    let text = mcp.refused("strategy_preview", no_lots);
    assert!(text.contains("needs `minimum_purchasable_lots`"), "{text}");
    // So does the holding limit (null for none).
    let mut no_limit = with(json!({"definition": definition(), "parameters": {}}));
    no_limit.as_object_mut().unwrap().remove("max_positions");
    let text = mcp.refused("strategy_preview", no_limit);
    assert!(text.contains("needs `max_positions`"), "{text}");
    let text = mcp.refused(
        "strategy_preview",
        with(json!({"definition": definition(), "parameters": {}, "max_positions": 0})),
    );
    assert!(
        text.contains("`max_positions` must be an integer from 1 or null"),
        "{text}"
    );
    // So do the budget and whether it follows the cash.
    for key in ["target_gross_budget_jpy", "budget_follows_cash"] {
        let mut without = with(json!({"definition": definition(), "parameters": {}}));
        without.as_object_mut().unwrap().remove(key);
        let text = mcp.refused("strategy_preview", without);
        assert!(text.contains(&format!("needs `{key}`")), "{text}");
    }
    for (key, bad) in [
        ("target_gross_budget_jpy", json!(0)),
        ("budget_follows_cash", json!("yes")),
    ] {
        let text = mcp.refused(
            "strategy_preview",
            with(json!({"definition": definition(), "parameters": {}, key: bad})),
        );
        assert!(text.contains(&format!("`{key}` must be")), "{text}");
    }
    let text = mcp.refused(
        "strategy_preview",
        with(json!({"definition": definition(), "parameters": {}, "parameter_sets": [{}]})),
    );
    assert!(text.contains("not both"), "{text}");
    let sets: Vec<Value> = (0..21).map(|p| json!({"p": p, "th": 0.4})).collect();
    let text = mcp.refused(
        "strategy_preview",
        with(json!({"definition": definition(), "parameter_sets": sets})),
    );
    assert!(text.contains("1 to 20 objects; got 21"), "{text}");
    let text = mcp.refused(
        "strategy_preview",
        with(json!({"strategy_id": "s1", "definition": definition()})),
    );
    assert!(text.contains("not both"), "{text}");
    let mut bad = definition();
    bad["entrance"] = json!("x");
    let text = mcp.refused("strategy_check", json!({"definition": bad}));
    assert!(text.contains("definition takes"), "{text}");
    assert!(text.contains("unexpected: entrance"), "{text}");
    let text = mcp.refused(
        "strategy_preview",
        with(json!({"definition": definition(), "parameters": {"p": "14"}})),
    );
    assert!(text.contains("`parameters.p` must be a number"), "{text}");
    let text = mcp.refused(
        "strategy_details",
        json!({"preview_id": "0", "kind": "trades", "page": -1}),
    );
    assert!(text.contains("`page` must be an integer"), "{text}");

    // Without a Service, each tool says to run start.
    for (name, args) in [
        ("strategy_list", json!({})),
        ("strategy_check", json!({"definition": definition()})),
        (
            "strategy_preview",
            with(json!({"definition": definition(), "parameters": {"p": 14, "th": 0.4}})),
        ),
        (
            "strategy_details",
            json!({"preview_id": "0", "kind": "trades"}),
        ),
    ] {
        let text = mcp.refused(name, args);
        assert!(
            text.starts_with("quantsdig: the Service is not running; run the start tool"),
            "{name}: {text}"
        );
    }

    // The DSL reference (round 9, P1) needs no Service: the screen's Help table in the
    // Strategy's words. `definition` is needed otherwise.
    let help = mcp.ok("strategy_check", json!({"help": true}))["help"].clone();
    let functions = help["functions"].as_array().unwrap();
    assert_eq!(functions.len(), qrp_feature::help().functions.len());
    let signature = |name: &str| {
        functions
            .iter()
            .find(|f| {
                f["signature"]
                    .as_str()
                    .unwrap()
                    .starts_with(&format!("{name}("))
            })
            .unwrap_or_else(|| panic!("{name}: {help}"))
    };
    assert_eq!(
        signature("rolling_mean")["example"],
        "rolling_mean(s.volume, 20)"
    );
    assert_eq!(
        signature("group_rank")["example"],
        "group_rank(pct_change(s.adj_close, 20), sec)"
    );
    assert!(
        signature("wilder_mean")["summary"]
            .as_str()
            .unwrap()
            .contains("start")
    );
    assert_eq!(
        help["imports"][0]["import"],
        "import primary jquants.equity.daily as s"
    );
    assert_eq!(help["imports"][0]["fields"][3]["name"], "s.close");
    assert_eq!(help["imports"][1]["fields"][0]["name"], "sec.value");
    assert!(help["operators"].as_str().unwrap().contains("max(a, b)"));
    let text = mcp.refused("strategy_check", json!({}));
    assert!(text.contains("needs `definition`"), "{text}");
    assert!(text.contains("`help: true`"), "{text}");
    let text = mcp.refused("strategy_check", json!({"help": "yes"}));
    assert!(text.contains("`help` must be a boolean"), "{text}");

    let started = mcp.call("start", json!({}));
    assert_eq!(started["isError"], false, "{started}");
    // A score needs a threshold (an empty one takes none, below): the script says so.
    let mut no_threshold = script_form(definition());
    no_threshold["script"] = json!(
        no_threshold["script"]
            .as_str()
            .unwrap()
            .replace(", threshold = $th", "")
    );
    let checked = mcp.ok("strategy_check", json!({"definition": no_threshold}));
    assert_eq!(
        checked["diagnostics"][0]["code"], "STRATEGY_ENTRY_THRESHOLD_REFERENCE",
        "{checked}"
    );
    env.ok(
        "PUT",
        "/api/setup/settings",
        json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1}),
    );
    let mut save = definition();
    save["name"] = json!("RSIで購入");
    save["human_confirmed"] = json!(true);
    assert_eq!(
        env.ok("POST", "/api/strategies", save),
        json!({"strategy_id": "s1", "version": 1})
    );

    // The list: saved versions, the priced range and the Settings.
    // Without arguments the versions come without their scripts; naming the Strategy gives them.
    // No currency bar in this home: the list of pairs that hold bars is there and empty.
    let first = mcp.ok("strategy_list", json!({}));
    assert_eq!(first["fx_pairs"], json!([]), "{first}");
    let brief = mcp.ok("strategy_list", json!({}));
    assert_eq!(brief["strategies"][0]["versions"][0]["name"], "RSIで購入");
    assert!(
        brief["strategies"][0]["versions"][0]
            .get("script")
            .is_none()
    );
    let listed = mcp.ok("strategy_list", json!({"brief": false}));
    assert_eq!(listed["strategies"][0]["strategy_id"], "s1");
    assert_eq!(listed["strategies"][0]["versions"][0]["name"], "RSIで購入");
    assert!(
        listed["strategies"][0]["versions"][0]["script"]
            .as_str()
            .unwrap()
            .contains("threshold = $th")
    );
    assert_eq!(listed["data"]["first"], sessions[0].to_string());
    assert_eq!(
        listed["data"]["last"],
        sessions[sessions.len() - 1].to_string()
    );
    assert_eq!(listed["settings"]["minimum_purchasable_lots"], 1);
    assert_eq!(listed["settings"]["withholding_tax"], true);
    // Before this day no instrument is a purchase target (population.md, the unit rule).
    assert_eq!(listed["data"]["buyable_from"], "2018-10-01");

    // The check: role diagnostics and parameters, without outlines.
    let checked = mcp.ok("strategy_check", json!({"definition": definition()}));
    assert_eq!(checked["diagnostics"], json!([]));
    assert_eq!(
        checked["parameters"],
        json!([{"name": "p", "kind": "Int", "default": 14},
               {"name": "th", "kind": "Number", "default": 0.4}])
    );
    assert!(checked.get("outlines").is_none());
    assert!(checked.get("help").is_none(), "the default stays small");
    let with_help = mcp.ok(
        "strategy_check",
        json!({"definition": definition(), "help": true}),
    );
    assert_eq!(with_help["diagnostics"], json!([]));
    assert_eq!(with_help["help"], help);
    let mut broken = definition();
    broken["entry"] = json!("linear_score(s.nothing, 0, 1)");
    let checked = mcp.ok("strategy_check", json!({"definition": broken}));
    assert_eq!(checked["diagnostics"][0]["role"], "entry", "{checked}");
    assert_eq!(checked["diagnostics"][0]["code"], "DSL_UNKNOWN_ASSET_FIELD");
    // The message lists the fields the alias has, so the writer need not guess one.
    let message = checked["diagnostics"][0]["message"].as_str().unwrap();
    assert!(message.chars().count() < 80, "{message}");
    let known = checked["diagnostics"][0]["known_fields"]
        .as_array()
        .unwrap();
    assert!(
        known.contains(&json!("volume")) && known.contains(&json!("close")),
        "{known:?}"
    );
    // With near names in the message the whole list is left out (it is in `help`).
    broken["entry"] = json!("linear_score(s.volum, 0, 1)");
    let near = mcp.ok("strategy_check", json!({"definition": broken}));
    let message = near["diagnostics"][0]["message"].as_str().unwrap();
    assert!(message.contains("近い名前: volume"), "{message}");
    assert!(near["diagnostics"][0].get("known_fields").is_none());
    // No role compiles: only the roles' diagnostics, not a misleading "declare $th".
    broken["exit"] = json!("rsi(s.close, $p) > 0.7");
    let checked = mcp.ok("strategy_check", json!({"definition": broken}));
    let roles: Vec<&Value> = checked["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| &d["role"])
        .collect();
    assert_eq!(roles, [&json!("entry"), &json!("exit")], "{checked}");

    // A Preview of the saved version: the same numbers as the API's own stream, without
    // the daily rows.
    let parameters = json!({"p": 14, "th": 0.4});
    // An empty Signal takes no threshold.
    let checked = mcp.ok(
        "strategy_check",
        json!({"definition": {
            "declarations": "import primary jquants.equity.daily as s",
            "filter": "s.close > 1", "entry": "", "exit": "s.close < 1",
        }}),
    );
    assert_eq!(checked["diagnostics"], json!([]), "{checked}");
    let saved = mcp.ok(
        "strategy_preview",
        with(json!({"strategy_id": "s1", "version": 1, "parameters": parameters})),
    );
    let runs = saved["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(run["parameters"], parameters);
    assert_eq!(saved["conditions"]["from"], from.as_str());
    assert_eq!(saved["conditions"]["commission_rate"], 0.001);
    assert!(saved["conditions"].get("parameters").is_none());
    assert!(run.get("equity_curve").is_none());
    let (status, stream) = env.http(
        "POST",
        "/api/strategies/preview",
        Some(with(
            json!({"strategy_id": "s1", "version": 1, "parameters": parameters}),
        )),
    );
    assert_eq!(status, 200);
    let events: Vec<Value> = stream
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let complete = events.last().unwrap();
    assert_eq!(complete["event"], "complete");
    for key in [
        "final_equity",
        "final_cash",
        "total_return",
        "maximum_drawdown",
        "drawdowns",
        "years",
    ] {
        assert_eq!(run[key], complete["result"][key], "{key}");
    }
    assert_eq!(run["fills"], complete["counts"]["fills"]);
    assert!(run["fills"].as_u64().unwrap() > 0, "{run}");
    assert_eq!(run["orders"], complete["counts"]["orders"]);
    // Decision counts (round 9, P2): the stream's, and they add up to the decisions table.
    let decisions = &run["decisions"];
    assert_eq!(*decisions, complete["decisions"]);
    let table = mcp.ok(
        "strategy_details",
        json!({"preview_id": run["preview_id"], "kind": "decisions"}),
    );
    assert_eq!(decisions["total"], table["total"]);
    let outcomes: u64 = decisions["outcomes"]
        .as_object()
        .unwrap()
        .values()
        .map(|n| n.as_u64().unwrap())
        .sum();
    assert_eq!(decisions["total"], outcomes);
    assert!(decisions["buys"]["filled"].as_u64().unwrap() > 0);
    assert_eq!(
        decisions["buys"]["signals"],
        decisions["outcomes"]["CANDIDATE"]
    );
    // Per-instrument totals (round 9, P4): largest first, adding up to the equity change.
    let instruments = mcp.ok(
        "strategy_details",
        json!({"preview_id": run["preview_id"], "kind": "instruments"}),
    );
    let rows = instruments["rows"].as_array().unwrap();
    assert!(!rows.is_empty() && rows.len() as u64 == instruments["total"].as_u64().unwrap());
    let contribution = |r: &Value| r["contribution"].as_f64().unwrap();
    assert!(
        rows.windows(2)
            .all(|w| contribution(&w[0]) >= contribution(&w[1]))
    );
    let parts: f64 = rows.iter().map(contribution).sum();
    let change = run["final_equity"].as_f64().unwrap() - 1_000_000.0;
    let cash_adjustment = instruments["cash_adjustment"].as_f64().unwrap();
    assert!(
        (parts + cash_adjustment - change).abs() < 1e-6,
        "{parts} {change}"
    );
    assert!((instruments["total_change"].as_f64().unwrap() - change).abs() < 1e-6);
    assert_eq!(
        rows.iter()
            .map(|r| r["buys"].as_u64().unwrap() + r["sells"].as_u64().unwrap())
            .sum::<u64>(),
        run["fills"].as_u64().unwrap()
    );
    assert_eq!(run["total_days"], sessions.len() - 20);
    // Costs as the screen computes them from the stream's fills.
    let fills: Vec<&Value> = events
        .iter()
        .filter(|e| e["event"] == "day")
        .flat_map(|e| e["fills"].as_array().unwrap())
        .collect();
    let tax: f64 = fills.iter().map(|f| f["tax"].as_f64().unwrap_or(0.0)).sum();
    let commission: f64 = fills
        .iter()
        .map(|f| f["cost"].as_f64().unwrap() - f["tax"].as_f64().unwrap_or(0.0))
        .sum();
    let traded: f64 = fills
        .iter()
        .map(|f| f["quantity"].as_f64().unwrap().abs() * f["price"].as_f64().unwrap())
        .sum();
    assert!((run["costs"]["commission"].as_f64().unwrap() - commission).abs() < 0.01);
    assert!((run["costs"]["tax"].as_f64().unwrap() - tax).abs() < 0.01);
    assert!((run["taxes_paid"].as_f64().unwrap() - tax).abs() < 0.01);
    assert_eq!(run["withholding_tax"], true);
    assert!((run["costs"]["traded"].as_f64().unwrap() - traded).abs() < 0.01);
    assert!(run["costs"]["slippage"].as_f64().unwrap() > 0.0);
    // The result is small: no per-day stream.
    let size = mcp.call(
        "strategy_preview",
        with(json!({"strategy_id": "s1", "version": 1, "parameters": parameters})),
    )["content"][0]["text"]
        .as_str()
        .unwrap()
        .len();
    assert!(size < stream.len() / 4, "{size} vs {}", stream.len());

    // A refused run gives the Service's code and diagnostics.
    let text = mcp.refused(
        "strategy_preview",
        with(json!({"definition": definition(), "parameters": {"p": 14}})),
    );
    assert!(
        text.starts_with(
            "quantsdig: DSL_PARAMETER_BINDING_REQUIRED (400): parameterは全ての宣言と一致する明示の値が必要です（宣言: $p、$th。不足: $th）"
        ),
        "{text}"
    );
    let text = mcp.refused(
        "strategy_preview",
        with(json!({"strategy_id": "s9", "version": 1, "parameters": parameters})),
    );
    assert!(
        text.starts_with(
            "quantsdig: STRATEGY_NOT_FOUND (404): s9 というStrategyはありません。保存済み: s1（版1）"
        ),
        "{text}"
    );
    // An unknown version names the saved ones.
    let text = mcp.refused(
        "strategy_preview",
        with(json!({"strategy_id": "s1", "version": 7, "parameters": parameters})),
    );
    assert!(
        text.starts_with(
            "quantsdig: STRATEGY_NOT_FOUND (404): s1 に版7はありません。保存済みの版: 1"
        ),
        "{text}"
    );

    // An inline definition and a sweep: one run per set, in order; a bad set is that run's
    // error and the others still run.
    let inline = mcp.ok(
        "strategy_preview",
        with(json!({"definition": definition(), "parameters": parameters})),
    );
    assert_eq!(inline["runs"][0]["final_equity"], run["final_equity"]);
    let sets = json!([{"p": 5, "th": 0.3}, {"p": 14.5, "th": 0.4}, {"p": 30, "th": 0.6}]);
    let swept = mcp.ok(
        "strategy_preview",
        with(json!({"definition": definition(), "parameter_sets": sets})),
    );
    let runs = swept["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[0]["parameters"], sets[0]);
    assert_eq!(runs[1]["parameters"], sets[1]);
    assert_eq!(
        runs[1]["error"]["code"], "DSL_PARAMETER_TYPE",
        "{}",
        runs[1]
    );
    assert!(runs[1]["error"]["diagnostics"].is_array());
    // The top of the answer says that one of three failed, which one and why.
    assert_eq!(swept["failed"]["count"], 1, "{swept}");
    assert_eq!(swept["failed"]["of"], 3);
    assert_eq!(swept["failed"]["runs"][0]["run"], 1);
    assert_eq!(swept["failed"]["runs"][0]["parameters"], sets[1]);
    assert_eq!(swept["failed"]["runs"][0]["code"], "DSL_PARAMETER_TYPE");
    assert!(swept["failed"]["runs"][0]["message"].is_string());
    assert_eq!(runs[2]["parameters"], sets[2]);
    assert_ne!(runs[0]["preview_id"], runs[2]["preview_id"]);
    // runs[1] failed (no preview_id); runs[0] and runs[2] are the 2 kept previews.
    assert_eq!(runs[0]["details_readable"], true);
    assert!(runs[1].get("details_readable").is_none());
    assert_eq!(runs[2]["details_readable"], true);
    mcp.ok(
        "strategy_details",
        json!({"preview_id": runs[0]["preview_id"], "kind": "trades"}),
    );
    assert_ne!(runs[0]["final_equity"], runs[2]["final_equity"]);
    // Every set failing is an error result that still lists the runs.
    let all_bad = mcp.call(
        "strategy_preview",
        with(json!({"definition": definition(), "parameter_sets": [{"p": 1.5, "th": 0.4}, {"p": 2.5, "th": 0.4}]})),
    );
    assert_eq!(all_bad["isError"], true);
    let listed: Value =
        serde_json::from_str(all_bad["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(listed["runs"].as_array().unwrap().len(), 2);
    assert!(all_bad.get("structuredContent").is_none());

    // Details of the newest preview, page by page; an evicted one is PREVIEW_EXPIRED.
    let newest = runs[2]["preview_id"].as_str().unwrap();
    let first = mcp.ok(
        "strategy_details",
        json!({"preview_id": newest, "kind": "decisions"}),
    );
    assert_eq!(first["page"], 0);
    assert_eq!(first["page_rows"], 50);
    let total = first["total"].as_u64().unwrap();
    assert!(total > 50, "{total}");
    assert_eq!(first["rows"].as_array().unwrap().len(), 50);
    let second = mcp.ok(
        "strategy_details",
        json!({"preview_id": newest, "kind": "decisions", "page": 1}),
    );
    assert_eq!(second["page"], 1);
    assert_ne!(second["rows"][0], first["rows"][0]);
    let trades = mcp.ok(
        "strategy_details",
        json!({"preview_id": newest, "kind": "trades"}),
    );
    assert_eq!(trades["total"], runs[2]["fills"]);
    let held = mcp.ok(
        "strategy_details",
        json!({"preview_id": newest, "kind": "holdings", "to": from}),
    );
    assert!(held["rows"].is_array());
    let text = mcp.refused(
        "strategy_details",
        json!({"preview_id": run["preview_id"], "kind": "trades"}),
    );
    assert!(
        text.starts_with("quantsdig: PREVIEW_EXPIRED (409)"),
        "{text}"
    );
    let text = mcp.refused(
        "strategy_details",
        json!({"preview_id": newest, "kind": "fills"}),
    );
    assert!(
        text.starts_with("quantsdig: INVALID_DETAILS (400)"),
        "{text}"
    );

    // Latency on this Data Plane: one Preview per call, and a sweep of 10 in one call.
    let mut elapsed = Vec::new();
    for p in 5..15 {
        let at = Instant::now();
        mcp.ok(
            "strategy_preview",
            with(json!({"definition": definition(), "parameters": {"p": p, "th": 0.4}})),
        );
        elapsed.push(at.elapsed().as_secs_f64() * 1000.0);
    }
    let sets: Vec<Value> = (5..15).map(|p| json!({"p": p, "th": 0.4})).collect();
    let at = Instant::now();
    let swept = mcp.ok(
        "strategy_preview",
        with(json!({"definition": definition(), "parameter_sets": sets})),
    );
    let sweep = at.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(swept["runs"].as_array().unwrap().len(), 10);
    let at = Instant::now();
    mcp.ok(
        "strategy_details",
        json!({"preview_id": swept["runs"][9]["preview_id"], "kind": "trades"}),
    );
    let details = at.elapsed().as_secs_f64() * 1000.0;
    elapsed.sort_by(f64::total_cmp);
    eprintln!(
        "mcp strategy_preview latency over {} days x {} instruments: single call median {:.1} ms (min {:.1}, max {:.1}); sweep of 10 in one call {:.1} ms ({:.1} ms per run); strategy_details {:.1} ms",
        sessions.len() - 20,
        CODES.len(),
        elapsed[elapsed.len() / 2],
        elapsed[0],
        elapsed[elapsed.len() - 1],
        sweep,
        sweep / 10.0,
        details,
    );

    // After stop, the tools say to start again.
    let stopped = mcp.call("stop", json!({}));
    assert_eq!(stopped["isError"], false, "{stopped}");
    let text = mcp.refused(
        "strategy_preview",
        with(json!({"strategy_id": "s1", "version": 1, "parameters": parameters})),
    );
    assert!(text.contains("run the start tool"), "{text}");
}

#[test]
fn mcp_saves_strategy_versions() {
    let env = Env::install();
    let sessions = ingest(&env.home().join("data"));
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );

    // Saving writes (a new version) but changes nothing that exists.
    let list = mcp.request("tools/list", json!({}));
    let tool = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "strategy_save")
        .unwrap()
        .clone();
    assert_eq!(
        tool["annotations"],
        json!({"readOnlyHint": false, "destructiveHint": false,
               "idempotentHint": false, "openWorldHint": false})
    );
    let description = tool["description"].as_str().unwrap();
    for needle in [
        "Saving adds a version and removes nothing",
        "have the user approve it",
        "Service is not running",
        "STRATEGY_NOT_FOUND",
        "Cost: milliseconds",
    ] {
        assert!(description.contains(needle), "{needle}: {description}");
    }
    assert_eq!(
        tool["inputSchema"]["required"],
        json!(["definition", "name", "description"])
    );
    // An unknown tool's error lists the save tool with the others.
    let unknown = mcp.request(
        "tools/call",
        json!({"name": "strategy_store", "arguments": {}}),
    );
    assert_eq!(unknown["error"]["code"], -32602);
    assert!(
        unknown["error"]["message"]
            .as_str()
            .unwrap()
            .contains("strategy_details, strategy_save"),
        "{unknown}"
    );

    let args = |extra: Value| {
        let mut args = json!({"definition": definition(), "name": "RSIで購入",
                              "description": "p=14、th=0.4で探索した結論"});
        for (k, v) in extra.as_object().unwrap() {
            if v.is_null() {
                args.as_object_mut().unwrap().remove(k);
            } else {
                args[k] = v.clone();
            }
        }
        args
    };

    // Wrong arguments, before the Service is asked.
    let text = mcp.refused("strategy_save", args(json!({"version": 2})));
    assert_eq!(
        text,
        "quantsdig: strategy_save takes definition, name, description, strategy_id, replaces; unexpected: version\n"
    );
    let text = mcp.refused("strategy_save", args(json!({"name": null})));
    assert!(
        text.starts_with("quantsdig: strategy_save needs `name`"),
        "{text}"
    );
    let text = mcp.refused("strategy_save", args(json!({"description": null})));
    assert!(
        text.starts_with("quantsdig: strategy_save needs `description`"),
        "{text}"
    );
    let text = mcp.refused("strategy_save", args(json!({"definition": null})));
    assert!(
        text.starts_with("quantsdig: strategy_save needs `definition`"),
        "{text}"
    );
    let text = mcp.refused("strategy_save", args(json!({"strategy_id": 1})));
    assert!(text.contains("`strategy_id` must be a string"), "{text}");
    let text = mcp.refused("strategy_save", args(json!({"name": ["a"]})));
    assert!(text.contains("`name` must be a string"), "{text}");
    let text = mcp.refused("strategy_save", args(json!({"definition": {}})));
    assert!(text.contains("needs `definition.script`"), "{text}");
    // Without a Service it says to run start.
    let text = mcp.refused("strategy_save", args(json!({})));
    assert!(
        text.starts_with("quantsdig: the Service is not running; run the start tool"),
        "{text}"
    );

    let started = mcp.call("start", json!({}));
    assert_eq!(started["isError"], false, "{started}");
    env.ok(
        "PUT",
        "/api/setup/settings",
        json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1}),
    );

    // A new Strategy, then its next version; both show in strategy_list.
    let saved = mcp.ok("strategy_save", args(json!({})));
    assert_eq!(
        saved,
        json!({"strategy_id": "s1", "version": 1, "parameters": [
            {"name": "p", "kind": "Int", "default": 14},
            {"name": "th", "kind": "Number", "default": 0.4}]})
    );
    let mut tuned = definition();
    tuned["declarations"] = json!("$p:10\n$th:0.5\nimport primary jquants.equity.daily as s");
    let next = mcp.ok(
        "strategy_save",
        args(json!({"definition": tuned, "strategy_id": "s1", "description": ""})),
    );
    assert_eq!(next["strategy_id"], "s1");
    assert_eq!(next["version"], 2);
    assert_eq!(next["parameters"][0]["default"], 10);
    let listed = mcp.ok("strategy_list", json!({"strategy_id": "s1"}));
    let strategies = listed["strategies"].as_array().unwrap();
    assert_eq!(strategies.len(), 1, "{listed}");
    let versions = strategies[0]["versions"].as_array().unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0]["name"], "RSIで購入");
    assert!(
        versions[0]["script"]
            .as_str()
            .unwrap()
            .starts_with(DECLARATIONS)
    );
    assert!(
        versions[1]["script"]
            .as_str()
            .unwrap()
            .starts_with("$p:10\n$th:0.5\nimport primary jquants.equity.daily as s")
    );
    // The list narrowed: without the scripts, one Strategy, one version; an unknown one names the saved.
    let brief = mcp.ok("strategy_list", json!({"brief": true}));
    let short = brief["strategies"][0]["versions"].as_array().unwrap();
    assert_eq!(short.len(), 2);
    assert!(
        short[0].get("script").is_none() && short[0]["name"] == "RSIで購入",
        "{brief}"
    );
    assert_eq!(brief["data"], listed["data"]);
    let one = mcp.ok("strategy_list", json!({"strategy_id": "s1", "version": 2}));
    assert_eq!(one["strategies"][0]["versions"], json!([versions[1]]));
    assert_eq!(
        mcp.refused("strategy_list", json!({"strategy_id": "s9"})),
        "quantsdig: strategy_list: no saved Strategy s9; saved: s1\n"
    );
    assert_eq!(
        mcp.refused("strategy_list", json!({"strategy_id": "s1", "version": 9})),
        "quantsdig: strategy_list: s1 has no such version; saved versions: 1, 2\n"
    );
    // What a changed definition changes against a saved version (the latest when none is named).
    let same = mcp.ok(
        "strategy_diff",
        json!({"definition": tuned, "strategy_id": "s1"}),
    );
    assert_eq!(
        same["against"],
        json!({"strategy_id": "s1", "version": 2, "name": "RSIで購入"})
    );
    assert_eq!((&same["same"], &same["diff"]), (&json!(true), &json!("")));
    let changed = mcp.ok(
        "strategy_diff",
        json!({"definition": tuned, "strategy_id": "s1", "version": 1}),
    );
    assert_eq!(
        (&changed["removed"], &changed["added"]),
        (&json!(2), &json!(2)),
        "{changed}"
    );
    assert!(
        changed["diff"]
            .as_str()
            .unwrap()
            .starts_with("@@ -1 +1 @@\n-$p:14\n-$th:0.4\n+$p:10\n+$th:0.5\n import primary"),
        "{changed}"
    );
    assert_eq!(
        changed["parameters"],
        json!({"added": [], "removed": [], "changed": [
            {"name": "p", "before": {"name": "p", "kind": "Int", "default": 14},
             "after": {"name": "p", "kind": "Int", "default": 10}},
            {"name": "th", "before": {"name": "th", "kind": "Number", "default": 0.4},
             "after": {"name": "th", "kind": "Number", "default": 0.5}}]})
    );
    assert!(
        mcp.refused(
            "strategy_diff",
            json!({"definition": tuned, "strategy_id": "s9"})
        )
        .starts_with("quantsdig: strategy_diff: no saved Strategy s9"),
    );

    // The saved version previews like the inline definition.
    let conditions = json!({"from": sessions[20].to_string(),
                            "to": sessions[sessions.len() - 1].to_string(),
                            "initial_cash": "1000000", "commission_rate": 0.001,
                            "slippage_bps": 5, "minimum_purchasable_lots": 1,
                            "target_gross_budget_jpy": 1_000_000,
                            "budget_follows_cash": false, "max_positions": null,
                            "parameters": {"p": 10, "th": 0.5}});
    let mut by_version = conditions.clone();
    by_version["strategy_id"] = json!("s1");
    by_version["version"] = json!(2);
    let mut inline = conditions;
    inline["definition"] = tuned;
    let by_version = mcp.ok("strategy_preview", by_version);
    let inline = mcp.ok("strategy_preview", inline);
    assert_eq!(
        by_version["runs"][0]["final_equity"],
        inline["runs"][0]["final_equity"]
    );
    assert!(by_version["runs"][0]["error"].is_null(), "{by_version}");

    // Refusals are the Service's codes; nothing is saved.
    let mut broken = definition();
    broken["entry"] = json!("linear_score(s.nothing, 0, 1)");
    let text = mcp.refused("strategy_save", args(json!({"definition": broken})));
    assert!(
        text.starts_with("quantsdig: DSL_UNKNOWN_ASSET_FIELD (400)"),
        "{text}"
    );
    let text = mcp.refused("strategy_save", args(json!({"strategy_id": "s9"})));
    assert!(
        text.starts_with("quantsdig: STRATEGY_NOT_FOUND (404)"),
        "{text}"
    );
    let text = mcp.refused("strategy_save", args(json!({"name": "二行\nの名前"})));
    assert!(
        text.starts_with("quantsdig: INVALID_STRATEGY (400)"),
        "{text}"
    );
    let listed = mcp.ok("strategy_list", json!({}));
    assert_eq!(listed["strategies"].as_array().unwrap().len(), 1);
    assert_eq!(
        listed["strategies"][0]["versions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

/// `qql_run` (docs/spec/qql.md §6): the tool's result is the HTTP API's, the run of each
/// caller is appended to the history with the code, view and Settings, look-ahead is refused
/// as a tool error, and a stopped Service is named.
/// A result is not kept: a page of an old run runs its history line again, over the code and
/// data of now, and tells how it compares with the line.
#[test]
fn a_page_runs_the_history_line_again_when_the_run_is_not_at_hand() {
    let env = Env::install();
    let sessions = ingest(&env.home().join("data"));
    assert!(sessions.len() > 24);
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    mcp.call("start", json!({}));
    let query = |from: usize| {
        json!({
            "kind": "search",
            "period": {"from": sessions[from].to_string(), "to": sessions[sessions.len() - 1].to_string()},
            "let": {"r5": "pct_change(s.adj_close, 5)"},
            "measure": {"xr": "fwd_excess(3)"},
            "group_by": ["bucket(r5, 2)"],
            "agg": {"n": "count()", "q": "daily_mean(xr)"},
        })
    };
    let first = env.ok("POST", "/api/qql/run", json!({"query": query(10)}));
    let run = first["run_id"].as_str().unwrap();
    // Newer runs push it out of the few kept in memory.
    for from in 11..=20 {
        env.ok("POST", "/api/qql/run", json!({"query": query(from)}));
    }
    let again = env.ok("GET", &format!("/api/qql/runs/{run}"), Value::Null);
    assert_eq!(again["result"]["rows"], first["rows"]);
    assert_eq!(again["result_digest"], first["result_digest"]);
    assert_eq!(again["same_as_history"], true);
    assert_eq!(again["history"]["result_digest"], first["result_digest"]);
    assert_eq!(again["history"]["code"], first["code"]);
    assert_eq!(again["code"], first["code"]);
    assert!(again["data_last_day"].is_string(), "{again}");
    // Nothing was written but the history and the scratch of the runs.
    assert!(!env.home().join("data/qql/runs").exists());
    assert!(!env.home().join("data/qql/results").exists());
}

/// The number a tool hands on is the Service's, to the last bit: the rows of `qql_run` by MCP
/// and by HTTP are the same text, and so are those of a sweep of many more numbers (旧番号 1890; a
/// reader that rounds a 17-digit decimal to within 1 ulp makes about one number in ten differ).
#[test]
fn the_numbers_of_a_tool_are_the_services_to_the_last_bit() {
    let env = Env::install();
    let sessions = ingest(&env.home().join("data"));
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    mcp.call("start", json!({}));
    env.sealed();
    let query = json!({
        "kind": "search",
        "period": {"from": sessions[10].to_string(), "to": sessions[sessions.len() - 1].to_string()},
        "let": {"r5": "pct_change(s.adj_close, 5)"},
        "measure": {"xr": "fwd_excess(3)"},
        "group_by": ["date"],
        "agg": {"n": "count()", "m": "mean(xr)", "q": "daily_mean(xr)", "sd": "std(xr)", "ic": "rank_corr(r5, xr)"},
    });
    // The numbers are the same to the last bit, not only to what a reader that rounds a
    // 17-digit decimal to within 1 ulp makes of them (旧番号 1890): the texts of the rows are the same
    // (both are the shortest text of the `f64`, so a bit apart is a character apart).
    let rows_text = |text: &str| -> String {
        let start = text.find("\"rows\":[").expect("rows") + "\"rows\":".len();
        let (mut depth, mut in_string, mut escaped) = (0, false, false);
        for (at, c) in text[start..].char_indices() {
            match (in_string, escaped, c) {
                (true, true, _) => escaped = false,
                (true, false, '\\') => escaped = true,
                (true, false, '"') => in_string = false,
                (true, false, _) => {}
                (false, _, '"') => in_string = true,
                (false, _, '[') => depth += 1,
                (false, _, ']') => {
                    depth -= 1;
                    if depth == 0 {
                        return text[start..start + at + 1].to_owned();
                    }
                }
                _ => {}
            }
        }
        panic!("rows are not closed: {text}");
    };
    let (status, screen_text) = env.http("POST", "/api/qql/run", Some(json!({"query": query})));
    assert_eq!(status, 200, "{screen_text}");
    let ai_text = mcp.call("qql_run", json!({"query": query}))["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(rows_text(&ai_text), rows_text(&screen_text));
    // The tool's answer says what was asked in a few keys (旧番号 1923: the numbers alone do not say the
    // period they are of); the Service's answer is not changed, and the numbers are the same.
    let ai: Value = serde_json::from_str(&ai_text).unwrap();
    let screen: Value = serde_json::from_str(&screen_text).unwrap();
    assert_eq!(
        ai["asked"],
        json!({"kind": "search", "period": query["period"]})
    );
    assert!(screen.get("asked").is_none());
    // The columns whose unit follows from the query say it; the answer's own column names are
    // the ones named, and the returns are fractions (0.01 is 1%), as the stated unit says.
    assert_eq!(
        ai["column_units"],
        json!({"n": "count", "m": "return_fraction", "q": "return_fraction",
               "sd": "return_fraction", "ic": "correlation"})
    );
    assert!(screen.get("column_units").is_none());
    let at = ai["columns"]
        .as_array()
        .unwrap()
        .iter()
        .position(|c| c == "m")
        .unwrap();
    let means: Vec<f64> = ai["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row[at].as_f64())
        .collect();
    assert!(!means.is_empty());
    assert!(means.iter().all(|m| m.abs() < 1.0), "{means:?}");
    for key in [
        "result_digest",
        "query_id",
        "code",
        "total_rows",
        "sessions",
    ] {
        assert_eq!(ai[key], screen[key], "{key}");
    }
    let numbers = rows_text(&screen_text).matches('.').count();
    assert!(
        numbers > 100,
        "the rows have numbers to compare: {screen_text}"
    );
}

#[test]
fn mcp_runs_qql_searches_through_the_service() {
    let env = Env::install();
    let sessions = ingest(&env.home().join("data"));
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    let list = mcp.request("tools/list", json!({}));
    let tool = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "qql_run")
        .unwrap()
        .clone();
    assert_eq!(tool["annotations"]["readOnlyHint"], true, "{tool}");
    assert_eq!(tool["inputSchema"]["required"], json!(["query"]));
    let query = json!({
        "kind": "search",
        "period": {"from": sessions[10].to_string(), "to": sessions[sessions.len() - 1].to_string()},
        "let": {"r5": "pct_change(s.adj_close, 5)"},
        "measure": {"xr": "fwd_excess(3)"},
        "group_by": ["bucket(r5, 2)"],
        "agg": {"n": "count()", "q": "daily_mean(xr)", "ic": "rank_corr(r5, xr)"},
    });
    let text = mcp.refused("qql_run", json!({"query": query}));
    assert!(text.contains("start"), "{text}");
    let text = mcp.refused("qql_run", json!({"q": {}}));
    assert!(text.contains("unexpected: q"), "{text}");

    let started = mcp.call("start", json!({}));
    assert_eq!(started["isError"], false, "{started}");
    env.sealed();
    let by_ai = mcp.ok("qql_run", json!({"query": query}));
    let by_screen = env.ok("POST", "/api/qql/run", json!({"query": query}));
    for key in [
        "columns",
        "rows",
        "total_rows",
        "total_groups",
        "query_id",
        "code",
        "view",
    ] {
        assert_eq!(by_ai[key], by_screen[key], "{key}");
    }
    // The canonical query is not sent back with a run (the caller wrote it); a plan has it.
    assert!(by_ai.get("query").is_none() && by_screen["query"].is_object());
    let plan = mcp.ok("qql_run", json!({"query": query, "explain": true}));
    assert_eq!(plan["query"], by_screen["query"]);
    assert_eq!(by_ai["columns"], json!(["bucket(r5, 2)", "ic", "n", "q"]));
    assert_eq!(by_ai["rows"].as_array().unwrap().len(), 2);
    assert_eq!(by_ai["settings"], Value::Null);
    assert_eq!(by_ai["query_id"].as_str().unwrap().len(), 64);
    // The result page's address, and its saved result (the latest run of the query).
    let id = by_ai["query_id"].as_str().unwrap();
    assert_eq!(by_screen["page"], format!("/qql/{id}"));
    assert_eq!(by_ai["page"], format!("/qql/{id}"));
    // Each run has its own id and page; the AI's link is the run's, which the screen's later
    // run of the same query does not change.
    let (run_ai, run_screen) = (
        by_ai["run_id"].as_str().unwrap(),
        by_screen["run_id"].as_str().unwrap(),
    );
    assert_eq!(run_ai.len(), 64);
    assert_ne!(run_ai, run_screen);
    assert_eq!(by_ai["run_page"], format!("/qql/run/{run_ai}"));
    assert_eq!(
        by_ai["page_url"],
        format!("http://127.0.0.1:{}/qql/run/{run_ai}", env.port)
    );
    let earlier = env.ok("GET", &format!("/api/qql/runs/{run_ai}"), Value::Null);
    assert_eq!(earlier["caller"], "ai");
    assert_eq!(earlier["run_id"], run_ai);
    assert_eq!(earlier["result"]["rows"], by_ai["rows"]);
    assert_eq!(earlier["series_runs"], 0);
    // A result is not kept: the page runs the history line again over the code and data of
    // now, and says which they are.
    assert!(!env.home().join("data/qql/runs").exists());
    assert!(!env.home().join("data/qql/results").exists());
    assert_eq!(earlier["result_digest"], by_ai["result_digest"]);
    assert_eq!(earlier["code"], by_ai["code"]);
    assert!(earlier["data_last_day"].is_string(), "{earlier}");
    let (status, _) = env.http("GET", &format!("/api/qql/runs/{}", "0".repeat(64)), None);
    assert_eq!(status, 404);
    let saved = env.ok("GET", &format!("/api/qql/results/{id}"), Value::Null);
    assert_eq!(saved["caller"], "screen");
    assert_eq!(saved["run_id"], run_screen);
    assert_eq!(saved["result"]["rows"], by_screen["rows"]);
    assert_eq!(saved["result_digest"], by_screen["result_digest"]);
    assert_eq!(saved.get("series"), None);
    assert_eq!(saved["series_runs"], 0);
    let (status, _) = env.http(
        "GET",
        &format!("/api/qql/results/{id}/charts/equity:0"),
        None,
    );
    assert_eq!(status, 404);
    let (status, _) = env.http("GET", &format!("/api/qql/results/{}", "0".repeat(64)), None);
    assert_eq!(status, 404);
    let (status, _) = env.http("GET", "/api/qql/results/..%2Fhistory", None);
    assert_eq!(status, 404);
    // Equal-weight excess returns: the buckets' daily means are opposite in sign.
    let q: Vec<f64> = by_ai["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r[3].as_f64().unwrap())
        .collect();
    assert!(q[0] * q[1] <= 0.0, "{q:?}");

    let text = mcp.refused(
        "qql_run",
        json!({"query": {"kind": "search", "period": query["period"], "measure": {"xr": "fwd_return(3)"}, "where": "xr > 0"}}),
    );
    assert!(text.contains("QQL_LOOKAHEAD"), "{text}");

    let history = fs::read_to_string(env.home().join("data/qql/history.jsonl")).unwrap();
    let entries: Vec<Value> = history
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(entries.len(), 3);
    assert_eq!(
        entries
            .iter()
            .map(|e| e["caller"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["ai", "screen", "ai"]
    );
    assert_eq!(entries[0]["query_id"], by_ai["query_id"]);
    assert_eq!(entries[0]["run_id"], by_ai["run_id"]);
    assert_eq!(entries[1]["run_id"], by_screen["run_id"]);
    assert_eq!(entries[0]["result_digest"], by_ai["result_digest"]);
    assert_eq!(entries[0]["code"], by_ai["code"]);
    assert_eq!(entries[0]["view"]["number"], by_ai["view"]["number"]);
    assert_eq!(entries[2]["outcome"], "QQL_LOOKAHEAD");
    // The lines are summaries: a run's rows are only in its saved result.
    assert!(entries[0].get("result").is_none(), "{}", entries[0]);
    assert_eq!(entries[2]["result"]["code"], "QQL_LOOKAHEAD");
    assert_eq!(entries[2]["query_id"], Value::Null);
    assert_eq!(entries[2]["run_id"], Value::Null);

    // The same history through the tool: the newest first without the queries, one kind,
    // the ones before a time, and one run with its query to run again.
    let results = mcp.ok("qql_results", json!({}));
    let runs = results["runs"].as_array().unwrap();
    assert_eq!(
        (runs.len(), &results["older"]),
        (3, &json!(false)),
        "{results}"
    );
    assert_eq!(runs[0]["outcome"], "QQL_LOOKAHEAD");
    assert!(
        runs[0]["page_url"].is_null() && runs[0].get("query").is_none(),
        "{results}"
    );
    assert_eq!(runs[2]["run_id"], by_ai["run_id"]);
    assert_eq!(
        (&runs[2]["kind"], &runs[2]["caller"]),
        (&json!("search"), &json!("ai"))
    );
    assert_eq!(runs[2]["about"]["period"], entries[0]["query"]["period"]);
    assert!(
        runs[2]["page_url"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/qql/run/{run_ai}")),
        "{results}"
    );
    let two = mcp.ok("qql_results", json!({"kind": "search", "limit": 1}));
    assert_eq!(two["runs"].as_array().unwrap().len(), 1);
    assert_eq!(two["older"], true);
    let before = mcp.ok("qql_results", json!({"before": runs[1]["at"]}));
    assert!(
        before["runs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|run| run["at"].as_str() < runs[1]["at"].as_str())
    );
    assert_eq!(
        mcp.ok("qql_results", json!({"kind": "portfolio"}))["runs"],
        json!([])
    );
    let one = mcp.ok("qql_results", json!({"run_id": run_ai}));
    assert_eq!(one["query"], entries[0]["query"]);
    assert_eq!(one["result_digest"], by_ai["result_digest"]);
    assert!(one["page_url"].as_str().unwrap().ends_with(run_ai), "{one}");
    let text = mcp.refused("qql_results", json!({"run_id": "0".repeat(64)}));
    assert!(text.contains("NOT_FOUND"), "{text}");
    let text = mcp.refused("qql_results", json!({"run_id": run_ai, "limit": 2}));
    assert_eq!(text, "quantsdig: qql_results: `run_id` is given alone\n");
    let text = mcp.refused("qql_results", json!({"kind": "a&b"}));
    assert_eq!(
        text,
        "quantsdig: qql_results: `kind` is not one of the history's values\n"
    );

    // The run's charts as images: the list, then one chart's PNG with the values it draws,
    // kept beside the run.
    let listed = mcp.ok("qql_chart", json!({"run_id": run_ai}));
    assert_eq!(
        listed["charts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["main:ic", "main:q"]
    );
    assert_eq!(listed["page_url"], by_ai["page_url"]);
    let result = mcp.call("qql_chart", json!({"run_id": run_ai, "chart": "main:q"}));
    assert_eq!(result["isError"], false, "{result}");
    let drawn: Value =
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(drawn["unit"], "percent");
    assert_eq!(
        drawn["series"][0]["values"],
        json!(
            by_ai["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r[3].clone())
                .collect::<Vec<_>>()
        )
    );
    let image = &result["content"][1];
    assert_eq!(image["type"], "image");
    assert_eq!(image["mimeType"], "image/png");
    // "\x89PNG" in base64.
    assert!(image["data"].as_str().unwrap().starts_with("iVBORw0KGgo"));
    let file = std::path::PathBuf::from(drawn["file"].as_str().unwrap());
    // The image is kept under the run and the digest of the result it was drawn from.
    assert!(
        // The path is the machine's own (backslashes on Windows).
        file.to_string_lossy()
            .replace('\\', "/")
            .contains(&format!("data/qql/charts/{run_ai}-")),
        "{file:?}"
    );
    assert!(file.exists());
    let (status, _) = env.http("GET", &format!("/api/qql/runs/{run_ai}/charts/7.png"), None);
    assert_eq!(status, 404);
    let text = mcp.refused("qql_chart", json!({"run_id": run_ai, "chart": "main:n"}));
    assert!(text.contains("main:ic, main:q"), "{text}");
    let text = mcp.refused("qql_chart", json!({"run_id": "abc"}));
    assert!(text.contains("64 hex"), "{text}");

    // The result page reads the same definitions: the list, then one chart, of a run or of
    // the query's latest run.
    let of_run = env.ok(
        "GET",
        &format!("/api/qql/runs/{run_ai}/charts"),
        Value::Null,
    );
    assert_eq!(of_run["charts"][1]["kind"], "bars");
    assert_eq!(of_run["charts"][1]["series"], drawn["series"]);
    assert_eq!(
        of_run["charts"][1]["data"],
        format!("/api/qql/runs/{run_ai}/charts/main:q")
    );
    for at in ["1", "main:q"] {
        let definition = env.ok(
            "GET",
            &format!("/api/qql/runs/{run_ai}/charts/{at}"),
            Value::Null,
        );
        assert_eq!(definition["id"], "main:q");
        assert_eq!(definition["series"], drawn["series"]);
    }
    // The result itself carries the same list, so the page reads the result once.
    let earlier = env.ok("GET", &format!("/api/qql/runs/{run_ai}"), Value::Null);
    assert_eq!(earlier["charts"], of_run["charts"]);
    let latest = env.ok("GET", &format!("/api/qql/results/{id}"), Value::Null);
    assert_eq!(
        latest["charts"][1]["data"],
        format!("/api/qql/results/{id}/charts/main:q")
    );
    assert_eq!(latest["charts"][1].get("image"), None);
    for missing in ["9", "main:n", "equity:0", "run:0", "run:x"] {
        let (status, _) = env.http(
            "GET",
            &format!("/api/qql/results/{id}/charts/{missing}"),
            None,
        );
        assert_eq!(status, 404, "{missing}");
    }
}

/// `qql_window` (docs/spec/qql.md §6): a window of a saved portfolio result opens as the
/// Preview it was run as, under the result's conditions, and its tables are read with
/// `strategy_details`.
#[test]
fn mcp_opens_a_window_of_a_saved_portfolio_result() {
    let env = Env::install();
    let sessions = ingest(&env.home().join("data"));
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    let started = mcp.call("start", json!({}));
    assert_eq!(started["isError"], false, "{started}");
    let query = json!({
        "kind": "portfolio",
        "strategy": {"definition": definition()},
        "parameters": {"p": 14, "th": 0.4},
        "period": {"from": sessions[10].to_string(), "to": sessions[sessions.len() - 1].to_string()},
        "windows": {"sessions": 20, "step_sessions": 10},
        "initial_cash": 1000000,
        "settings": {"target_gross_budget_jpy": 1000000, "minimum_purchasable_lots": 1},
        "vary": [{"name": "cash", "patches": {
            "a": {"initial_cash": 1000000},
            "b": {"initial_cash": 300000},
        }}],
        "commission_rate": 0.001,
        "slippage_bps": 5,
        "select": ["*"],
    });
    // The plan comes without a run and without a line in the history.
    let plan = mcp.ok("qql_run", json!({"query": query, "explain": true}));
    assert_eq!(plan["plan"]["runs"], 2);
    assert!(
        plan["text"]
            .as_str()
            .unwrap()
            .contains("拒否される流し方: 0本"),
        "{plan}"
    );
    assert!(plan.get("run_id").is_none());
    // Two of the run side by side on one account (docs/spec/qql.md 2.12): the cash covers
    // both, so nothing is left out and each is the run it is alone.
    let one = |name: &str, priority: u32| {
        let mut sub = query.clone();
        let map = sub.as_object_mut().unwrap();
        for key in ["windows", "vary", "select"] {
            map.remove(key);
        }
        json!({"name": name, "priority": priority, "portfolio": sub})
    };
    let side_by_side = mcp.ok(
        "qql_run",
        json!({"query": {
            "kind": "account", "cash": 2000000, "share": "fixed",
            "operations": [one("first", 1), one("second", 2)],
        }}),
    );
    assert_eq!(side_by_side["kind"], "account", "{side_by_side}");
    assert_eq!(side_by_side["left_out"]["count"], 0);
    let listed = side_by_side["operations"].as_array().unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0]["alone"], listed[1]["alone"]);
    // To the yen: the replay adds each fill's cost per share, the run adds it per fill.
    let equity = |of: &str| listed[0][of]["final_equity"].as_f64().unwrap();
    assert!((equity("in_account") - equity("alone")).abs() < 1e-3);
    assert!(side_by_side["run_id"].is_string());
    let result = mcp.ok("qql_run", json!({"query": query}));
    // What `select` leaves out changes neither the id nor the digest.
    let mut plain = query.clone();
    plain.as_object_mut().unwrap().remove("select");
    let small = mcp.ok("qql_run", json!({"query": plain}));
    assert_eq!(small["query_id"], result["query_id"]);
    assert_eq!(small["query_id"], plan["query_id"]);
    assert_eq!(small["result_digest"], result["result_digest"]);
    assert!(small.get("rows").is_none());
    assert_eq!(small["groups"], result["groups"]);
    let run_id = result["run_id"].as_str().unwrap();
    let rows = result["rows"].as_array().unwrap();
    assert!(rows.len() >= 2, "{result}");
    for (run, window) in [(0, 0), (1, rows.len() - 1)] {
        let opened = mcp.ok(
            "qql_window",
            json!({"run_id": run_id, "run": run, "window": window}),
        );
        let row = &rows[window]["runs"][run];
        assert_eq!(opened["result"]["total_return"], row["total_return"]);
        assert_eq!(opened["result"]["final_equity"], row["final_equity"]);
        assert_eq!(opened["counts"]["fills"], row["fills"]);
        assert_eq!(opened["run"], run);
        assert_eq!(opened["window"], window);
        assert_eq!(
            opened["decision_start"].as_str().unwrap()[..10],
            rows[window]["from"]
        );
        assert_eq!(
            opened["label"]["initial_cash"],
            result["runs"][run]["initial_cash"]
        );
        assert_eq!(opened["request"]["settings"]["minimum_purchasable_lots"], 1);
        let trades = mcp.ok(
            "strategy_details",
            json!({"preview_id": opened["preview_id"], "kind": "trades"}),
        );
        assert!(trades["total"].is_u64(), "{trades}");
    }
    let text = mcp.refused(
        "qql_window",
        json!({"run_id": run_id, "run": 2, "window": 0}),
    );
    assert!(text.contains("QQL_INVALID_QUERY"), "{text}");
    let text = mcp.refused("qql_window", json!({"run_id": run_id, "run": 0}));
    assert!(text.contains("window"), "{text}");
    let text = mcp.refused("qql_window", json!({"run_id": "zz", "run": 0, "window": 0}));
    assert!(text.contains("run_id"), "{text}");
}

#[test]
fn mcp_lists_the_callable_features_and_checks_a_call() {
    let env = Env::install();
    ingest(&env.home().join("data"));
    env.qrp(&["start"]);
    let rsi = "$Period:14\ninput primary c: equity_bar\n100 - 100 / (1 + wilder_mean(clip(difference(c.close), 0, 100000), $Period, start=\"2024-01-02T00:00:00Z\")\n  / wilder_mean(clip(-difference(c.close), 0, 100000), $Period, start=\"2024-01-02T00:00:00Z\"))";
    for name in ["rsi", "RSI 14"] {
        env.ok(
            "POST",
            "/api/features",
            json!({"name": name, "description": "Wilder RSI", "purpose": "逆張り",
                   "source": rsi, "human_confirmed": true}),
        );
    }
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );

    // A client that does not know a Feature cannot use it: the tool lists them with the call.
    let list = mcp.request("tools/list", json!({}));
    let tool = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "feature_list")
        .unwrap()
        .clone();
    assert_eq!(tool["annotations"]["readOnlyHint"], true);
    let listed = mcp.ok("feature_list", json!({}));
    let features = listed["features"].as_array().unwrap();
    assert_eq!(features.len(), 2, "{listed}");
    let rsi_row = features.iter().find(|f| f["name"] == "rsi").unwrap();
    assert_eq!(rsi_row["callable"], true);
    assert_eq!(rsi_row["call"], "rsi(s, Period=14)");
    assert_eq!(rsi_row["latest_version"], 1);
    assert_eq!(rsi_row["source"], rsi);
    let other = features.iter().find(|f| f["name"] == "RSI 14").unwrap();
    assert_eq!(other["callable"], false);
    assert!(other["why_not"].is_string());
    assert!(listed["call_syntax"].as_str().unwrap().contains("name@N"));
    let text = mcp.refused("feature_list", json!({"all": true}));
    assert_eq!(
        text,
        "quantsdig: feature_list takes no arguments; unexpected: all\n"
    );

    // The DSL reference tells the syntax, and a call checks like a pasted formula.
    let help = mcp.ok("strategy_check", json!({"help": true}));
    assert!(
        help["help"]["feature_calls"]
            .as_str()
            .unwrap()
            .contains("Period=14")
    );
    let called = json!({
        "declarations": "$p:14\n$th:0.4\nimport primary jquants.equity.daily as s",
        "entry": "linear_score(rsi(s, Period=$p), 0, 100)",
        "exit": EXIT, "entry_threshold": "$th"});
    let checked = mcp.ok("strategy_check", json!({"definition": called}));
    assert_eq!(checked["diagnostics"], json!([]), "{checked}");
    let mut broken = called.clone();
    broken["entry"] = json!("linear_score(rsi(s, Perod=$p), 0, 100)");
    let checked = mcp.ok("strategy_check", json!({"definition": broken}));
    assert_eq!(checked["diagnostics"][0]["role"], "entry", "{checked}");
}

#[test]
fn instruments_judges_an_unsaved_definition_and_lists_its_trades() {
    let env = Env::install();
    let sessions = ingest(&env.home().join("data"));
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    let started = mcp.call("start", json!({}));
    assert_eq!(started["isError"], false, "{started}");
    let mut save = definition();
    save["name"] = json!("RSIで購入");
    save["human_confirmed"] = json!(true);
    assert_eq!(
        env.ok("POST", "/api/strategies", save),
        json!({"strategy_id": "s1", "version": 1})
    );
    let query = |strategy: Value, extra: Value| {
        let mut q = json!({
            "kind": "instruments",
            "strategy": strategy,
            "parameters": {"p": 14, "th": 0.4},
            "period": {"from": sessions[10].to_string(), "to": sessions[sessions.len() - 1].to_string()},
            "commission_rate": 0.001,
            "slippage_bps": 5,
            "top": 5,
        });
        for (k, v) in extra.as_object().unwrap() {
            q[k] = v.clone();
        }
        q
    };
    let saved = mcp.ok(
        "qql_run",
        json!({"query": query(json!({"id": "s1", "version": 1}), json!({}))}),
    );
    // Nothing is saved for this one: the definition is in the query.
    let unsaved = mcp.ok(
        "qql_run",
        json!({"query": query(json!({"definition": definition()}), json!({}))}),
    );
    for key in ["instruments", "trades", "e", "d", "worst", "best"] {
        assert_eq!(saved[key], unsaved[key], "{key}");
    }
    assert!(saved["trades"]["total"].as_u64().unwrap() > 0, "{saved}");
    // The Exit changed in the query only: another answer, and the trades listed.
    let mut quick = definition();
    quick["exit"] = json!("position.bars_held >= 3");
    let listed = mcp.ok(
        "qql_run",
        json!({"query": query(
            json!({"definition": quick}),
            json!({"trade_list": {"limit": 1000, "exit_terms": true}}),
        )}),
    );
    let rows = listed["trade_list"]["rows"].as_array().unwrap();
    assert_eq!(
        rows.len() as u64,
        listed["trades"]["total"].as_u64().unwrap()
    );
    assert!(
        rows.iter()
            .all(|r| r["exit"] == "EXIT" || r["exit"] == "OPEN")
    );
    // Variants of the saved version's Exit, paired on the first trades.
    let both = mcp.ok(
        "qql_run",
        json!({"query": query(
            json!({"id": "s1", "version": 1}),
            json!({"variants": {
                "saved": {},
                "quick": {"exit_drop": [EXIT], "exit_held_add": ["position.bars_held >= 3"]},
            }, "baseline": "saved"}),
        )}),
    );
    // The variants come in the order of their names.
    let variants = both["variants"].as_array().unwrap();
    let names: Vec<&str> = variants
        .iter()
        .map(|v| v["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["quick", "saved"], "{both}");
    assert_eq!(variants[1]["e"], saved["e"]);
    assert_eq!(variants[0]["e"], listed["e"]);
    assert_eq!(both["paired"]["baseline"], "saved");
    assert_eq!(both["paired"]["variants"][0]["name"], "quick");
}

/// A variant is the query of its patched definition written out: every field a patch may
/// change (the share sold by exit1 included, which a run keeps beside its definition) gives
/// what the same field written in `strategy.definition` gives.
#[test]
fn a_variant_gives_what_its_definition_written_out_gives_for_each_patched_field() {
    let env = Env::install();
    let sessions = ingest(&env.home().join("data"));
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    let started = mcp.call("start", json!({}));
    assert_eq!(started["isError"], false, "{started}");
    let query = |strategy: Value, extra: Value| {
        let mut q = json!({
            "kind": "instruments",
            "strategy": strategy,
            "parameters": {"p": 14, "th": 0.4},
            "period": {"from": sessions[10].to_string(), "to": sessions[sessions.len() - 1].to_string()},
            "commission_rate": 0.001,
            "slippage_bps": 5,
            "top": 5,
        });
        for (k, v) in extra.as_object().unwrap() {
            q[k] = v.clone();
        }
        q
    };
    // An Exit that sells part on the 2nd session and the rest on the 5th.
    let mut base = definition();
    base["exit"] = json!("position.bars_held >= 5");
    base["exit1"] = json!("position.bars_held >= 2");
    // Each patch of a variant beside the role-by-role edit that writes the same definition
    // out (`"SCRIPT"`: the patch is the whole edited script).
    let patches = [
        (
            "exit1_ratio",
            json!({"exit1_ratio": 0.1}),
            json!({"exit1_ratio": 0.1}),
        ),
        (
            "exit1_ratio",
            json!({"exit1_ratio": 0.9}),
            json!({"exit1_ratio": 0.9}),
        ),
        (
            "script",
            json!("SCRIPT"),
            json!({"exit1": "position.bars_held >= 3"}),
        ),
        (
            "exit_held_drop and exit_held_add",
            json!({"exit_held_drop": ["position.bars_held >= 5"], "exit_held_add": ["position.bars_held >= 4"]}),
            json!({"exit": "position.bars_held >= 4"}),
        ),
        (
            "entry_add",
            json!({"entry_add": ["s.close > 0"]}),
            json!({"filter": "s.close > 0"}),
        ),
        (
            "parameters",
            json!({"parameters": {"p": 10, "th": 0.6}}),
            json!({}),
        ),
    ];
    let mut answers = Vec::new();
    for (field, patch, edits) in &patches {
        let mut written = base.clone();
        let mut parameters = json!({"p": 14, "th": 0.4});
        for (k, v) in edits.as_object().unwrap() {
            written[k.as_str()] = v.clone();
        }
        let patch = if patch == "SCRIPT" {
            json!({"script": script_form(written.clone())["script"]})
        } else {
            patch.clone()
        };
        if let Some(changed) = patch["parameters"].as_object() {
            for (name, value) in changed {
                parameters[name] = value.clone();
            }
        }
        let from = &base;
        let base_parameters = json!({"p": 14, "th": 0.4});
        let direct = mcp.ok(
            "qql_run",
            json!({"query": query(
                json!({"definition": written}),
                json!({"parameters": parameters, "trade_list": {"limit": 10000}}),
            )}),
        );
        let varied = mcp.ok(
            "qql_run",
            json!({"query": query(
                json!({"definition": from}),
                json!({"parameters": base_parameters,
                       "variants": {"base": {}, "patched": patch.clone()}, "baseline": "base",
                       "trade_list": {"limit": 10000}}),
            )}),
        );
        let patched = varied["variants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "patched")
            .unwrap();
        assert_eq!(patched["e"], direct["e"], "{field} {patch}: e");
        assert_eq!(
            patched["trade_list"], direct["trade_list"],
            "{field} {patch}: trades"
        );
        answers.push(direct["e"].to_string());
    }
    // The engine's path (a broker's table) reads the share the same way.
    for ratio in [0.1, 0.9] {
        let mut written = base.clone();
        written["exit1_ratio"] = json!(ratio);
        let direct = mcp.ok(
            "qql_run",
            json!({"query": query(
                json!({"definition": written}),
                json!({"provider": "TACHIBANA"}),
            )}),
        );
        let varied = mcp.ok(
            "qql_run",
            json!({"query": query(
                json!({"definition": base}),
                json!({"provider": "TACHIBANA",
                       "variants": {"base": {}, "patched": {"exit1_ratio": ratio}},
                       "baseline": "base"}),
            )}),
        );
        let patched = varied["variants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == "patched")
            .unwrap();
        assert_eq!(
            patched["e"], direct["e"],
            "engine path, exit1_ratio {ratio}"
        );
    }
    // The two shares are two answers (else this test would say nothing about them).
    assert_ne!(answers[0], answers[1], "{answers:?}");
}

/// `deflate` counts the runs of the same saved Strategy that the history holds besides the
/// query's own (docs/spec/qql.md §2.7b), once for each different run, however often it was
/// run; a result run again from its line counts what it counted.
/// A history that holds lines the ledger of tries was not made from, as that of a data root
/// written by a build from before the ledger: the next run makes the ledger from it.
fn the_ledger_is_to_be_made_again(data_root: &std::path::Path) {
    std::fs::remove_file(data_root.join("qql").join("tried.rebuilt")).unwrap();
}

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
fn deflate_counts_the_runs_tried_before() {
    let env = Env::install();
    let sessions = ingest(&env.home().join("data"));
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    let started = mcp.call("start", json!({}));
    assert_eq!(started["isError"], false, "{started}");
    let mut save = definition();
    save["name"] = json!("RSIで購入");
    save["human_confirmed"] = json!(true);
    assert_eq!(
        env.ok("POST", "/api/strategies", save),
        json!({"strategy_id": "s1", "version": 1})
    );
    let query = |cashes: &[(&str, i64)]| {
        let patches: serde_json::Map<String, Value> = cashes
            .iter()
            .map(|(name, cash)| ((*name).to_owned(), json!({"initial_cash": cash})))
            .collect();
        json!({
            "kind": "portfolio",
            "strategy": {"id": "s1", "version": 1},
            "parameters": {"p": 14, "th": 0.4},
            "period": {"from": sessions[10].to_string(), "to": sessions[sessions.len() - 1].to_string()},
            "windows": {"sessions": 20, "step_sessions": 10},
            "initial_cash": 1000000,
            "settings": {"target_gross_budget_jpy": 1000000, "minimum_purchasable_lots": 1},
            "vary": [{"name": "cash", "patches": patches}],
            "commission_rate": 0.001,
            "slippage_bps": 5,
            "deflate": true,
            "select": ["deflated"],
        })
    };
    let trials = |answer: &Value| answer["deflated"]["trials"].clone();
    // Nothing before: the query's two runs.
    let first = query(&[("a", 1_000_000), ("b", 300_000)]);
    let one = mcp.ok("qql_run", json!({"query": first}));
    assert_eq!(
        trials(&one),
        json!({"this_query": 2, "prior": 0, "total": 2, "family": "s1",
               "lines_read": 0, "lines_unreadable": 0, "complete": true,
               "sharpes_from_history": 0})
    );
    // The same query again tries nothing new.
    let again = mcp.ok("qql_run", json!({"query": first}));
    assert_eq!(trials(&again)["prior"], 0);
    assert_eq!(trials(&again)["total"], 2);
    assert_eq!(again["deflated"]["trials"]["lines_read"], 1);
    // Another cash is a new try, and the two before count whatever the labels say.
    let wider = query(&[("x", 1_000_000), ("y", 500_000), ("z", 200_000)]);
    let two = mcp.ok("qql_run", json!({"query": wider}));
    assert_eq!(trials(&two)["this_query"], 3);
    assert_eq!(trials(&two)["prior"], 1); // 300000 was tried; 1000000 is this query's own
    assert_eq!(trials(&two)["total"], 4);
    assert_eq!(trials(&two)["lines_read"], 2);
    // A query without `deflate` has no section and tries are not counted for it.
    let mut plain = first.clone();
    plain.as_object_mut().unwrap().remove("deflate");
    let silent = mcp.ok("qql_run", json!({"query": plain}));
    assert!(silent.get("deflated").is_none());
    // The first run, run again from its line (the page reads it so), counts what it
    // counted then: nothing before it. The live results hold eight, so more runs push it out
    // and the page runs it again.
    for k in 0..9 {
        let other = query(&[("a", 100_000 + 10_000 * k)]);
        mcp.ok("qql_run", json!({"query": other}));
    }
    let run_id = one["run_id"].as_str().unwrap();
    let saved = env.ok("GET", &format!("/api/qql/runs/{run_id}"), Value::Null);
    assert_eq!(saved["result"]["deflated"]["trials"]["prior"], 0, "{saved}");
    assert_eq!(saved["result"]["deflated"]["trials"]["total"], 2);
    assert_eq!(saved["result_digest"], one["result_digest"]);
    // A definition written in the query names no saved Strategy, whatever its `source` says
    // (a caller could write any): the history of s1 is not counted for it.
    let probe = query(&[("a", 1_000_000)]);
    let counted = mcp.ok("qql_run", json!({"query": probe}));
    let mut direct = query(&[("a", 1_000_000), ("w", 123_456)]);
    direct["strategy"] = json!({"definition": definition()});
    direct["source"] = json!({"id": "s1", "version": 1});
    let unsaved = mcp.ok("qql_run", json!({"query": direct}));
    assert_eq!(trials(&unsaved)["prior"], 0, "{unsaved}");
    assert_eq!(trials(&unsaved)["family"], Value::Null);
    assert_eq!(trials(&unsaved)["total"], 2);
    // And its line does not count for the saved Strategy later: the 123456 it tried is not
    // among the tries of s1 (the line says its strategy was written in the query).
    let after = mcp.ok("qql_run", json!({"query": probe}));
    assert_eq!(
        trials(&after)["prior"],
        trials(&counted)["prior"],
        "{after}"
    );
    assert_eq!(
        trials(&after)["lines_read"].as_u64().unwrap(),
        trials(&counted)["lines_read"].as_u64().unwrap() + 1,
        "only the probe's own line was added"
    );
    // Every one of these runs left its row in the ledger of tries.
    let rows = the_ledger_of_tries_follows_the_history(&env.home().join("data"), &["portfolio"]);
    assert!(rows >= 3, "{rows} rows");
    // `evidence`: the run's answer is written as a new file in the caller's directory, and
    // nothing of it is asked of the Service (the tool's other arguments are as without it).
    let kept_in = env.home().join("kept by the caller");
    std::fs::create_dir(&kept_in).unwrap();
    let asked = query(&[("u", 1_000_000), ("v", 300_000)]);
    let with = mcp.ok(
        "qql_run",
        json!({"query": asked, "evidence": kept_in.to_str().unwrap()}),
    );
    let file = std::path::PathBuf::from(with["evidence"]["file"].as_str().unwrap());
    assert_eq!(file.parent(), Some(kept_in.as_path()));
    let kept: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(kept["evidence_format"], 1);
    // What the answer held, as it was given (its rows cut to the tool's limits), with the
    // digest of the whole result.
    for key in [
        "query_id",
        "run_id",
        "code",
        "view",
        "result_digest",
        "kind",
        "windows",
    ] {
        assert_eq!(kept[key], with[key], "{key}");
        assert!(!kept[key].is_null(), "{key}");
    }
    assert!(kept.get("series").is_none() && kept.get("evidence").is_none());
    // The file keeps the canonical query, which the answer leaves out.
    assert!(kept["query"].is_object() && with.get("query").is_none());
    assert_eq!(std::fs::read_dir(&kept_in).unwrap().count(), 1);
    for wrong in [
        json!("not/absolute"),
        json!(kept_in.join("missing").to_str().unwrap()),
        json!(1),
    ] {
        let refused = mcp.call("qql_run", json!({"query": asked, "evidence": wrong}));
        assert_eq!(refused["isError"], true, "{refused}");
        assert!(refused.to_string().contains("evidence"), "{refused}");
    }
    assert_eq!(std::fs::read_dir(&kept_in).unwrap().count(), 1);
    // A line of the history that does not parse may have been a try: the number of tries is
    // then unknown, and the answer says so and gives no DSR (the PSR does not need it).
    let history = env.home().join("data").join("qql").join("history.jsonl");
    let kept = std::fs::read(&history).unwrap();
    let mut torn = kept.clone();
    torn.extend_from_slice(b"{\"query_id\": \"torn\n");
    std::fs::write(&history, &torn).unwrap();
    the_ledger_is_to_be_made_again(&env.home().join("data"));
    let unknown = mcp.ok(
        "qql_run",
        json!({"query": query(&[("q", 1_000_000), ("r", 400_000)])}),
    );
    assert_eq!(trials(&unknown)["lines_unreadable"], 1, "{unknown}");
    assert_eq!(trials(&unknown)["complete"], false);
    let best = &unknown["deflated"]["best"];
    assert!(
        best["dsr"].is_null() && best["sr0_daily"].is_null(),
        "{best}"
    );
    assert!(best["dsr_unavailable"].is_string());
    // A history that cannot be read at all is not an empty one: the query stops.
    let mut broken = std::fs::read(&history).unwrap();
    broken.extend_from_slice(b"\xff\xfe\n");
    std::fs::write(&history, &broken).unwrap();
    the_ledger_is_to_be_made_again(&env.home().join("data"));
    let refused = mcp.call(
        "qql_run",
        json!({"query": query(&[("m", 1_000_000), ("n", 450_000)])}),
    );
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(
        refused.to_string().contains("QQL_HISTORY_UNREADABLE"),
        "{refused}"
    );
    // Without `deflate` the history is not read.
    let mut plain = query(&[("m", 1_000_000)]);
    plain.as_object_mut().unwrap().remove("deflate");
    let fine = mcp.call("qql_run", json!({"query": plain}));
    assert_eq!(fine["isError"], false, "{fine}");
}

#[test]
fn deflate_counts_a_run_under_other_settings_as_another_try() {
    let env = Env::install();
    let sessions = ingest(&env.home().join("data"));
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    let started = mcp.call("start", json!({}));
    assert_eq!(started["isError"], false, "{started}");
    env.ok(
        "PUT",
        "/api/setup/settings",
        json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1}),
    );
    let mut save = definition();
    save["name"] = json!("RSIで購入");
    save["human_confirmed"] = json!(true);
    assert_eq!(
        env.ok("POST", "/api/strategies", save),
        json!({"strategy_id": "s1", "version": 1})
    );
    // The query names its Settings (the budget and the minimum lots decide the result).
    let query = |budget: u64, lots: u64| {
        json!({
            "kind": "portfolio",
            "strategy": {"id": "s1", "version": 1},
            "parameters": {"p": 14, "th": 0.4},
            "period": {"from": sessions[10].to_string(), "to": sessions[sessions.len() - 1].to_string()},
            "windows": {"sessions": 20, "step_sessions": 10},
            "initial_cash": 1000000,
            "settings": {"target_gross_budget_jpy": budget, "minimum_purchasable_lots": lots},
            "vary": [{"name": "cash", "patches": {"a": {"initial_cash": 1_000_000}, "b": {"initial_cash": 300_000}}}],
            "commission_rate": 0.001,
            "slippage_bps": 5,
            "deflate": true,
            "select": ["deflated"],
        })
    };
    let trials = |answer: &Value| answer["deflated"]["trials"].clone();
    // Without `settings` the query is refused, and the answer says the data settings to copy.
    let mut bare = query(1_000_000, 1);
    bare.as_object_mut().unwrap().remove("settings");
    let refused = mcp.refused("qql_run", json!({"query": bare}));
    assert!(refused.contains("QQL_SETTINGS_REQUIRED"), "{refused}");
    assert!(
        refused.contains("予算 1000000 円・最低単元数 1"),
        "{refused}"
    );
    let explained = mcp.refused("qql_run", json!({"query": bare, "explain": true}));
    assert!(explained.contains("QQL_SETTINGS_REQUIRED"), "{explained}");
    let first = mcp.ok("qql_run", json!({"query": query(1_000_000, 1)}));
    assert_eq!(trials(&first)["prior"], 0);
    assert_eq!(trials(&first)["total"], 2);
    // The same question under the same Settings tries nothing new.
    let again = mcp.ok("qql_run", json!({"query": query(1_000_000, 1)}));
    assert_eq!(again["query_id"], first["query_id"]);
    assert_eq!(trials(&again)["prior"], 0, "{again}");
    // Another budget is another question (another id) and the same runs are other tries.
    let other = mcp.ok("qql_run", json!({"query": query(2_000_000, 1)}));
    assert_ne!(other["query_id"], first["query_id"]);
    assert_eq!(trials(&other)["this_query"], 2);
    assert_eq!(trials(&other)["prior"], 2, "{other}");
    assert_eq!(trials(&other)["total"], 4);
    assert_eq!(trials(&other)["complete"], true);
    // A line of a kind that no longer exists (`signal`, renamed `condition` on 2026-11-11) is
    // read like any other line: the count goes on and is still complete, and the line's own
    // page is refused as an invalid query (no alias reads the old name), not as a failure of
    // the history.
    let history = env.home().join("data").join("qql").join("history.jsonl");
    let old_run = "b".repeat(64);
    let old_line = json!({
        "at": "2026-11-01T00:00:00Z", "caller": "ai", "query_id": "a".repeat(64),
        "run_id": old_run, "query": {"kind": "signal", "signal": "s.close > 0"},
        "code": "x", "view": null, "settings": null, "outcome": "OK", "elapsed_ms": 1,
        "result_digest": "c".repeat(64),
    });
    let mut text = std::fs::read_to_string(&history).unwrap();
    text.push_str(&format!("{old_line}\n"));
    std::fs::write(&history, text).unwrap();
    the_ledger_is_to_be_made_again(&env.home().join("data"));
    let past_old = mcp.ok("qql_run", json!({"query": query(2_000_000, 1)}));
    assert_eq!(
        trials(&past_old)["prior"],
        trials(&other)["prior"],
        "{past_old}"
    );
    assert_eq!(trials(&past_old)["lines_unreadable"], 0, "{past_old}");
    assert_eq!(trials(&past_old)["complete"], true, "{past_old}");
    let (status, body) = env.http("GET", &format!("/api/qql/runs/{old_run}"), None);
    assert_eq!(status, 400, "{body}");
    assert!(body.contains("QQL_INVALID_QUERY"), "{body}");
    // The minimum lots are part of the Settings too: with the same budget, other lots change
    // the result and are other tries.
    let lots = mcp.ok("qql_run", json!({"query": query(2_000_000, 5)}));
    assert_ne!(lots["query_id"], other["query_id"]);
    assert_eq!(trials(&lots)["this_query"], 2);
    assert_eq!(trials(&lots)["prior"], 4, "{lots}");
    assert_eq!(trials(&lots)["total"], 6);
    assert_eq!(trials(&lots)["complete"], true);
    // A line from before the Settings were required (its query names none; the line records the
    // Service's) is read with what it recorded: the same tries as the explicit query it equals.
    let text = std::fs::read_to_string(&history).unwrap();
    let first_line: Value = text
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|line| line["outcome"] == "OK" && line["query"]["kind"] == "portfolio")
        .unwrap();
    let mut legacy = first_line.clone();
    legacy["run_id"] = json!("d".repeat(64));
    legacy["query"].as_object_mut().unwrap().remove("settings");
    legacy["settings"] =
        json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1});
    let mut grown = text.clone();
    grown.push_str(&format!("{legacy}\n"));
    std::fs::write(&history, &grown).unwrap();
    the_ledger_is_to_be_made_again(&env.home().join("data"));
    let with_legacy = mcp.ok("qql_run", json!({"query": query(3_000_000, 1)}));
    assert_eq!(trials(&with_legacy)["prior"], 6, "{with_legacy}");
    assert_eq!(trials(&with_legacy)["complete"], true, "{with_legacy}");
    // And that line, run again from the history, is not refused for naming no Settings.
    let (status, body) = env.http("GET", &format!("/api/qql/runs/{}", "d".repeat(64)), None);
    assert_eq!(status, 200, "{body}");
    // A line that recorded no Settings, for a query that names none, cannot be told apart
    // from either: the count is unknown and the DSR is not given.
    legacy["settings"] = Value::Null;
    legacy["run_id"] = json!("e".repeat(64));
    let mut grown = text;
    grown.push_str(&format!("{legacy}\n"));
    std::fs::write(&history, grown).unwrap();
    the_ledger_is_to_be_made_again(&env.home().join("data"));
    let unknown = mcp.ok("qql_run", json!({"query": query(3_000_000, 1)}));
    assert_eq!(trials(&unknown)["complete"], false, "{unknown}");
    assert!(unknown["deflated"]["best"]["dsr"].is_null());
}

#[test]
fn deflate_takes_the_variance_from_the_sharpe_ratios_kept_over_the_same_sample() {
    let env = Env::install();
    let sessions = ingest(&env.home().join("data"));
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    let started = mcp.call("start", json!({}));
    assert_eq!(started["isError"], false, "{started}");
    let mut save = definition();
    save["name"] = json!("RSIで購入");
    save["human_confirmed"] = json!(true);
    assert_eq!(
        env.ok("POST", "/api/strategies", save),
        json!({"strategy_id": "s1", "version": 1})
    );
    let query = |cashes: &[(&str, i64)], sessions_per_window: u64| {
        let patches: serde_json::Map<String, Value> = cashes
            .iter()
            .map(|(name, cash)| ((*name).to_owned(), json!({"initial_cash": cash})))
            .collect();
        json!({
            "kind": "portfolio",
            "strategy": {"id": "s1", "version": 1},
            "parameters": {"p": 14, "th": 0.4},
            "period": {"from": sessions[10].to_string(), "to": sessions[sessions.len() - 1].to_string()},
            "windows": {"sessions": sessions_per_window, "step_sessions": sessions_per_window},
            "initial_cash": 1000000,
            "settings": {"target_gross_budget_jpy": 1000000, "minimum_purchasable_lots": 1},
            "vary": [{"name": "cash", "patches": patches}],
            "commission_rate": 0.001,
            "slippage_bps": 5,
            "deflate": true,
            "select": ["deflated"],
        })
    };
    // Two runs over one sample: their Sharpe ratios are kept with the sample.
    let first = mcp.ok(
        "qql_run",
        json!({"query": query(&[("a", 1_000_000), ("b", 300_000)], 20)}),
    );
    assert_eq!(first["deflated"]["sr_variance_source"], "runs", "{first}");
    assert_eq!(first["deflated"]["sr_variance_n"], 2);
    assert!(first["deflated"]["sample"].is_string());
    // One run alone has no variance of its own; the two before, measured over the same
    // windows, give it one.
    let lone = mcp.ok("qql_run", json!({"query": query(&[("c", 500_000)], 20)}));
    let d = &lone["deflated"];
    assert_eq!(d["sample"], first["deflated"]["sample"]);
    assert_eq!(d["sr_variance_source"], "runs_and_history", "{lone}");
    assert_eq!(d["trials"]["sharpes_from_history"], 2);
    assert_eq!(d["sr_variance_n"], 3);
    assert_eq!(d["trials"]["total"], 3);
    assert!(d["best"]["dsr"].is_number(), "{lone}");
    assert!(d["best"]["sr0_daily"].is_number());
    // Windows of another length make another sample: nothing is taken from the first,
    // and nothing stands in for the variance.
    let other = mcp.ok("qql_run", json!({"query": query(&[("d", 400_000)], 15)}));
    let d = &other["deflated"];
    assert_ne!(d["sample"], first["deflated"]["sample"]);
    assert_eq!(d["trials"]["sharpes_from_history"], 0);
    assert_eq!(d["sr_variance_source"], "unavailable");
    assert_eq!(d["sr_variance_n"], 1);
    assert!(d["best"]["dsr"].is_null());
    // Run again from its line, the lone run counts the Sharpe ratios it counted: those before it.
    for k in 0..9 {
        mcp.ok(
            "qql_run",
            json!({"query": query(&[("a", 100_000 + 10_000 * k)], 20)}),
        );
    }
    let run_id = lone["run_id"].as_str().unwrap();
    let saved = env.ok("GET", &format!("/api/qql/runs/{run_id}"), Value::Null);
    assert_eq!(
        saved["result"]["deflated"]["best"], lone["deflated"]["best"],
        "{saved}"
    );
    assert_eq!(saved["result_digest"], lone["result_digest"]);
}

/// An overwrite leaves the version it started from out of the history, and a delete takes the
/// Strategy out of the list.
#[test]
fn mcp_overwrites_and_deletes_a_strategy() {
    let env = Env::install();
    ingest(&env.home().join("data"));
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    let list = mcp.request("tools/list", json!({}));
    let tool = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "strategy_delete")
        .unwrap()
        .clone();
    assert_eq!(
        tool["annotations"],
        json!({"readOnlyHint": false, "destructiveHint": true,
               "idempotentHint": false, "openWorldHint": false})
    );
    assert!(
        tool["description"]
            .as_str()
            .unwrap()
            .contains("have the user approve it")
    );

    // Wrong arguments, before the Service is asked.
    let text = mcp.refused("strategy_delete", json!({}));
    assert!(
        text.contains("strategy_delete needs `strategy_id`"),
        "{text}"
    );
    let text = mcp.refused("strategy_delete", json!({"strategy_id": "s1/../x"}));
    assert!(
        text.contains("strategy_delete needs `strategy_id`"),
        "{text}"
    );
    let save = |extra: Value| {
        let mut args = json!({"definition": definition(), "name": "RSIで購入", "description": ""});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        args
    };
    let text = mcp.refused("strategy_save", save(json!({"replaces": 1})));
    assert!(text.contains("`replaces` must be a version"), "{text}");
    let text = mcp.refused(
        "strategy_save",
        save(json!({"strategy_id": "s1", "replaces": 0})),
    );
    assert!(text.contains("`replaces` must be a version"), "{text}");

    let started = mcp.call("start", json!({}));
    assert_eq!(started["isError"], false, "{started}");
    env.ok(
        "PUT",
        "/api/setup/settings",
        json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1}),
    );
    let first = mcp.ok("strategy_save", save(json!({})));
    assert_eq!(
        (&first["strategy_id"], &first["version"]),
        (&json!("s1"), &json!(1))
    );
    // An overwrite of the latest version: a new version, and the one it started from hidden.
    let over = mcp.ok(
        "strategy_save",
        save(json!({"strategy_id": "s1", "replaces": 1})),
    );
    assert_eq!(over["version"], 2);
    let listed = mcp.ok("strategy_list", json!({}));
    let versions = listed["strategies"][0]["versions"].as_array().unwrap();
    let hidden: Vec<bool> = versions
        .iter()
        .map(|v| v["hidden"].as_bool().unwrap_or(false))
        .collect();
    assert_eq!(hidden.iter().filter(|h| **h).count(), 1, "{listed}");
    // Not when a later version was saved meanwhile.
    let text = mcp.refused(
        "strategy_save",
        save(json!({"strategy_id": "s1", "replaces": 1})),
    );
    assert!(text.contains("STRATEGY_CHANGED"), "{text}");

    let text = mcp.refused("strategy_delete", json!({"strategy_id": "s9"}));
    assert!(text.contains("STRATEGY_NOT_FOUND"), "{text}");
    let deleted = mcp.ok("strategy_delete", json!({"strategy_id": "s1"}));
    assert_eq!(deleted["strategy_id"], "s1", "{deleted}");
    let listed = mcp.ok("strategy_list", json!({}));
    assert_eq!(listed["strategies"], json!([]), "{listed}");
}

/// `feature_save` and `part_save`: the screen's save, with the client's approval of the call as
/// the confirmation. The source is compiled before anything is written, so one that does not
/// compile saves nothing; a taken name is refused; a later version keeps the earlier ones.
#[test]
fn mcp_saves_a_feature_and_a_part_after_the_compile_check() {
    let env = Env::install();
    ingest(&env.home().join("data"));
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    let list = mcp.request("tools/list", json!({}));
    for name in ["feature_save", "part_save"] {
        let tool = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap()
            .clone();
        assert_eq!(
            tool["annotations"],
            json!({"readOnlyHint": false, "destructiveHint": false,
                   "idempotentHint": false, "openWorldHint": false}),
            "{name}"
        );
        assert!(
            tool["description"]
                .as_str()
                .unwrap()
                .contains("have the user approve it"),
            "{name}"
        );
    }

    // Wrong arguments, before the Service is asked.
    let text = mcp.refused("feature_save", json!({"name": "ma20"}));
    assert!(text.contains("feature_save needs `source`"), "{text}");
    let text = mcp.refused(
        "feature_save",
        json!({"source": "x", "name": "a", "description": "", "human_confirmed": true}),
    );
    assert!(text.contains("human_confirmed"), "{text}");
    let text = mcp.refused("part_save", json!({"source": "x", "name": "a"}));
    assert!(text.contains("part_save needs `description`"), "{text}");

    let started = mcp.call("start", json!({}));
    assert_eq!(started["isError"], false, "{started}");

    let source = "input primary c: equity_bar\nrolling_mean(c.close, 20)";
    let saved = mcp.ok(
        "feature_save",
        json!({"source": source, "name": "ma20", "description": "20日の移動平均", "purpose": "試し"}),
    );
    assert_eq!(
        (&saved["feature_id"], &saved["version"]),
        (&json!("f1"), &json!(1)),
        "{saved}"
    );
    let features = mcp.ok("feature_list", json!({}));
    assert_eq!(features["features"][0]["name"], "ma20", "{features}");
    // A source that does not compile saves nothing, and says why.
    let text = mcp.refused(
        "feature_save",
        json!({"source": "input primary c: equity_bar\nc.nofield", "name": "broken",
               "description": ""}),
    );
    assert!(text.contains("DSL_"), "{text}");
    let features = mcp.ok("feature_list", json!({}));
    assert_eq!(
        features["features"].as_array().unwrap().len(),
        1,
        "{features}"
    );
    // The name of another Feature is refused; the next version of the Feature is kept beside
    // the first.
    let text = mcp.refused(
        "feature_save",
        json!({"source": source, "name": "ma20", "description": ""}),
    );
    assert!(text.contains("FEATURE_NAME_TAKEN"), "{text}");
    let next = mcp.ok(
        "feature_save",
        json!({"source": "input primary c: equity_bar\nrolling_mean(c.close, 25)",
               "name": "ma20", "description": "25日", "feature_id": "f1"}),
    );
    assert_eq!(next["version"], 2, "{next}");

    let part = "$N:5\ninput primary s: equity_bar\nhigh = rolling_max(s.close, $N)\nexport high\n";
    let saved = mcp.ok(
        "part_save",
        json!({"source": part, "name": "channel", "description": "高値"}),
    );
    assert_eq!(
        (&saved["part_id"], &saved["version"]),
        (&json!("p1"), &json!(1)),
        "{saved}"
    );
    let text = mcp.refused(
        "part_save",
        json!({"source": "input primary s: equity_bar\ny = s.nofield\nexport y\n",
               "name": "broken", "description": ""}),
    );
    assert!(text.contains("DSL_"), "{text}");
    let (_, parts) = env.http("GET", "/api/parts", None);
    let parts: Value = serde_json::from_str(&parts).unwrap();
    assert_eq!(parts["parts"].as_array().unwrap().len(), 1, "{parts}");
    // A part's name stays the same in a later version.
    let text = mcp.refused(
        "part_save",
        json!({"source": part, "name": "other", "description": "", "part_id": "p1"}),
    );
    assert!(text.contains("PART_NAME_CHANGED"), "{text}");
    let next = mcp.ok(
        "part_save",
        json!({"source": part, "name": "channel", "description": "高値2", "part_id": "p1"}),
    );
    assert_eq!(next["version"], 2, "{next}");
}

/// What `exit_return` tells of an exit's branches it can never take (`exit_notes`, qql.md) reaches
/// every way a search is run: the screen's HTTP API, the Service's own MCP (`POST /mcp`), the MCP of
/// the command line (`quantsdig mcp`) and the page of a saved result, as the same field at the
/// same place (the top of an answer; `result` of a saved page). An exit with nothing to tell
/// has no such field, and an answer with it has its rows, as without.
#[test]
fn exit_notes_come_through_every_way_a_search_is_run() {
    let env = Env::install();
    let sessions = ingest(&env.home().join("data"));
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    mcp.call("start", json!({}));
    env.sealed();
    let query = |exit_held: &str| {
        json!({
            "kind": "search",
            "period": {"from": sessions[10].to_string(), "to": sessions[12].to_string()},
            "where": "s.close > 1000",
            "exits": {"x": {"declarations": "import primary jquants.equity.daily as s",
                            "exit_held": exit_held, "horizon": 10}},
            "measure": {"r": "exit_return(x)", "st": "exit_state(x)"},
            "agg": {"n": "count()", "r": "mean(r)", "st": "mean(st)"},
        })
    };
    let told = query("s.close < position.entry_price * 0.5 | position.bars_held >= 9");
    let quiet = query("s.close < position.entry_price * 0.5 | position.bars_held >= 8");
    let rpc = |q: &Value| {
        let (status, body) = env.http(
            "POST",
            "/mcp",
            Some(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                        "params": {"name": "qql_run", "arguments": {"query": q}}})),
        );
        assert_eq!(status, 200, "{body}");
        let answer: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(answer["result"]["isError"], false, "{body}");
        serde_json::from_str::<Value>(answer["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap()
    };
    let screen = env.ok("POST", "/api/qql/run", json!({"query": told}));
    let notes = screen["exit_notes"].as_array().expect("exit_notes").clone();
    assert_eq!(notes.len(), 1, "{screen}");
    assert_eq!(notes[0]["kind"], "bars_held");
    assert_eq!(notes[0]["exit"], "x");
    assert_eq!(notes[0]["role"], "exit_held");
    assert_eq!(notes[0]["condition"], "position.bars_held >= 9");
    // The Service's own MCP and the command line's MCP: the same JSON.
    for (way, answer) in [
        ("POST /mcp", rpc(&told)),
        ("quantsdig mcp", mcp.ok("qql_run", json!({"query": told}))),
    ] {
        assert_eq!(answer["exit_notes"], screen["exit_notes"], "{way}");
        assert_eq!(answer["rows"], screen["rows"], "{way}");
        assert_eq!(answer["result_digest"], screen["result_digest"], "{way}");
    }
    // The page of the saved result: inside `result`.
    let run = screen["run_id"].as_str().unwrap();
    let page = env.ok("GET", &format!("/api/qql/runs/{run}"), Value::Null);
    assert_eq!(page["result"]["exit_notes"], screen["exit_notes"]);
    // The same exit one session earlier has nothing to tell: no field, in every way.
    let plain = env.ok("POST", "/api/qql/run", json!({"query": quiet}));
    assert!(plain.get("exit_notes").is_none(), "{plain}");
    assert!(rpc(&quiet).get("exit_notes").is_none());
    assert!(
        mcp.ok("qql_run", json!({"query": quiet}))
            .get("exit_notes")
            .is_none()
    );
    // A search with no exit reads as it did.
    let search = json!({
        "kind": "search",
        "period": {"from": sessions[10].to_string(), "to": sessions[sessions.len() - 1].to_string()},
        "let": {"r5": "pct_change(s.adj_close, 5)"},
        "measure": {"xr": "fwd_excess(3)"},
        "group_by": ["bucket(r5, 2)"],
        "agg": {"n": "count()", "q": "daily_mean(xr)"},
    });
    assert!(
        env.ok("POST", "/api/qql/run", json!({"query": search}))
            .get("exit_notes")
            .is_none()
    );
    // The refusal of a branch no stage can meet is told the same way.
    let refused = env.http(
        "POST",
        "/api/qql/run",
        Some(json!({"query": query("position.stage >= 2 | position.bars_held >= 5")})),
    );
    assert_eq!(refused.0, 400, "{}", refused.1);
    assert!(
        refused.1.contains("QQL_INVALID_QUERY") && refused.1.contains("position.stage >= 2"),
        "{}",
        refused.1
    );
    let mut exit1 = query("position.bars_held >= 5");
    exit1["exits"]["x"]["exit1"] = json!("position.stage >= 1");
    let text = mcp.refused("qql_run", json!({"query": exit1}));
    assert!(
        text.contains("exit1") && text.contains("position.stage >= 1"),
        "{text}"
    );
}

/// What an answer holds, as `path -> type` (`string`, `number`, `bool`, `array`, `object`,
/// `(empty)` for an array with no element). An object's keys are followed down to
/// `SHAPE_DEPTH` names; an array's first element is `path[]`. A null is not recorded: a
/// field that is null in one answer and a value in another has no type to keep.
const SHAPE_DEPTH: usize = 4;

fn shape(
    value: &Value,
    path: &str,
    depth: usize,
    into: &mut std::collections::BTreeMap<String, String>,
) {
    let kind = match value {
        Value::Null => return,
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(items) if items.is_empty() => "(empty)",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    };
    if !path.is_empty() {
        into.insert(path.to_owned(), kind.to_owned());
    }
    if depth >= SHAPE_DEPTH {
        return;
    }
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                let next = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                shape(v, &next, depth + 1, into);
            }
        }
        Value::Array(items) if !items.is_empty() => {
            shape(&items[0], &format!("{path}[]"), depth + 1, into);
        }
        _ => {}
    }
}

/// The recorded answers of the read tools and the saves (a Strategy is saved and a preview
/// run first, in a temporary home). Each is `name: shape`, in one object.
fn recorded_answers(env: &Env, mcp: &mut Mcp, sessions: &[Date]) -> Value {
    env.ok(
        "PUT",
        "/api/setup/settings",
        json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1}),
    );
    let (from, to) = (
        sessions[20].to_string(),
        sessions[sessions.len() - 1].to_string(),
    );
    let conditions = json!({"from": from, "to": to, "initial_cash": "1000000",
                            "commission_rate": 0.001, "slippage_bps": 5,
                            "minimum_purchasable_lots": 1,
                            "target_gross_budget_jpy": 1_000_000,
                            "budget_follows_cash": false, "max_positions": null});
    let mut answers: Vec<(&str, Value)> = Vec::new();
    answers.push(("strategy_list/empty", mcp.ok("strategy_list", json!({}))));
    answers.push((
        "strategy_save",
        mcp.ok(
            "strategy_save",
            json!({"definition": definition(), "name": "RSIで購入", "description": "試験"}),
        ),
    ));
    answers.push(("strategy_list/brief", mcp.ok("strategy_list", json!({}))));
    answers.push((
        "strategy_list/all",
        mcp.ok("strategy_list", json!({"brief": false})),
    ));
    answers.push((
        "strategy_list/one",
        mcp.ok("strategy_list", json!({"strategy_id": "s1"})),
    ));
    answers.push((
        "strategy_check/ok",
        mcp.ok("strategy_check", json!({"definition": definition()})),
    ));
    let mut broken = definition();
    broken["entry"] = json!("linear_score(s.cloze, 0, 1)");
    answers.push((
        "strategy_check/diagnostics",
        mcp.ok("strategy_check", json!({"definition": broken})),
    ));
    answers.push((
        "strategy_check/help",
        mcp.ok("strategy_check", json!({"help": true})),
    ));
    answers.push((
        "strategy_diff",
        mcp.ok(
            "strategy_diff",
            json!({"definition": definition(), "strategy_id": "s1"}),
        ),
    ));
    let mut preview = conditions.clone();
    preview["strategy_id"] = json!("s1");
    preview["version"] = json!(1);
    preview["parameters"] = json!({"p": 14, "th": 0.4});
    let previewed = mcp.ok("strategy_preview", preview);
    let preview_id = previewed["runs"][0]["preview_id"].clone();
    answers.push(("strategy_preview", previewed));
    for (name, kind) in [
        ("strategy_details/decisions", "decisions"),
        ("strategy_details/trades", "trades"),
        ("strategy_details/instruments", "instruments"),
    ] {
        answers.push((
            name,
            mcp.ok(
                "strategy_details",
                json!({"preview_id": preview_id, "kind": kind}),
            ),
        ));
    }
    answers.push(("feature_list", mcp.ok("feature_list", json!({}))));
    answers.push(("qql_examples/all", mcp.ok("qql_examples", json!({}))));
    answers.push((
        "qql_examples/search",
        mcp.ok("qql_examples", json!({"kind": "search"})),
    ));
    let query = json!({
        "kind": "search",
        "period": {"from": sessions[10].to_string(), "to": sessions[sessions.len() - 1].to_string()},
        "let": {"r5": "pct_change(s.adj_close, 5)"},
        "measure": {"xr": "fwd_excess(3)"},
        "group_by": ["bucket(r5, 2)"],
        "agg": {"n": "count()", "q": "daily_mean(xr)", "ic": "rank_corr(r5, xr)"},
    });
    let run = mcp.ok("qql_run", json!({"query": query}));
    let run_id = run["run_id"].clone();
    answers.push(("qql_run/search", run));
    answers.push((
        "qql_run/explain",
        mcp.ok("qql_run", json!({"query": query, "explain": true})),
    ));
    answers.push(("qql_results/list", mcp.ok("qql_results", json!({}))));
    answers.push((
        "qql_results/one",
        mcp.ok("qql_results", json!({"run_id": run_id})),
    ));
    answers.push((
        "handbook_search",
        mcp.ok("handbook_search", json!({"query": "取得 失敗"})),
    ));
    answers.push(("handbook_read/chapters", mcp.ok("handbook_read", json!({}))));
    let mut shapes = serde_json::Map::new();
    for (name, answer) in answers {
        let mut paths = std::collections::BTreeMap::new();
        shape(&answer, "", 0, &mut paths);
        shapes.insert(name.to_owned(), json!(paths));
    }
    Value::Object(shapes)
}

/// The shape of what the tools answer is kept (runtime.md §1.3, 答えの形の版): a client
/// that has learned the answers must not find a field gone or of another type without the
/// number in `serverInfo.answerFormat` going up. An added field is not a change. When this
/// fails: if the removal or the new type is meant, raise `ANSWER_FORMAT` (mcp.rs), add a row
/// to the table in runtime.md and record the shapes again with `QRP_RECORD_ANSWER_SHAPES=1
/// cargo test -p qrp-cli --test mcp_strategy the_answers_of_the_tools_keep_their_shape`.
#[test]
fn the_answers_of_the_tools_keep_their_shape() {
    let env = Env::install();
    let sessions = ingest(&env.home().join("data"));
    let mut mcp = Mcp::spawn(&env);
    let init = mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    let format = init["result"]["serverInfo"]["answerFormat"]
        .as_u64()
        .unwrap();
    let started = mcp.call("start", json!({}));
    assert_eq!(started["isError"], false, "{started}");
    env.sealed();
    let actual = recorded_answers(&env, &mut mcp, &sessions);

    let golden_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden/mcp_answer_shapes.json");
    let golden: Option<Value> = fs::read_to_string(&golden_path)
        .ok()
        .map(|t| serde_json::from_str(&t).unwrap());
    let advice = "If this is meant: raise ANSWER_FORMAT (crates/qrp-cli/src/mcp.rs), add a row to \
the 答えの形の版 table in docs/spec/runtime.md, and record the shapes again with \
QRP_RECORD_ANSWER_SHAPES=1. If not, restore the field.";
    let recording = std::env::var_os("QRP_RECORD_ANSWER_SHAPES").is_some();
    if let Some(golden) = &golden {
        // The recorded shapes are of the number the build has (raising the number is what
        // allows a removal), and recording under the same number keeps every recorded field.
        let same_number = golden["answer_format"] == format;
        if !recording {
            assert!(
                same_number,
                "answerFormat is {format}, the recorded shapes are of {}. {advice}",
                golden["answer_format"]
            );
        }
        if same_number {
            let lost = lost_shapes(golden, &actual);
            assert!(lost.is_empty(), "{}\n{advice}", lost.join("\n"));
        }
    }
    if recording {
        let text =
            serde_json::to_string_pretty(&json!({"answer_format": format, "answers": actual}))
                .unwrap();
        fs::write(&golden_path, text + "\n").unwrap();
    }
}

/// What the recorded answers hold that the answers now do not, or hold as another type.
fn lost_shapes(golden: &Value, actual: &Value) -> Vec<String> {
    let mut lost = Vec::new();
    for (name, recorded) in golden["answers"].as_object().unwrap() {
        let Some(now) = actual[name.as_str()].as_object() else {
            lost.push(format!("{name}: the call is not recorded now"));
            continue;
        };
        for (path, kind) in recorded.as_object().unwrap() {
            match now.get(path) {
                Some(k) if k == kind => {}
                Some(k) => lost.push(format!("{name}: `{path}` was {kind}, is {k}")),
                None => {
                    // Under an array that is empty now there is nothing to compare.
                    let under_empty = path
                        .match_indices("[]")
                        .any(|(i, _)| now.get(&path[..i]).is_some_and(|k| k == "(empty)"));
                    if !under_empty {
                        lost.push(format!("{name}: `{path}` ({kind}) is gone"));
                    }
                }
            }
        }
    }
    lost
}

/// Every example `qql_examples` gives runs as it is on the short synthetic data (about 23
/// months, `qrp_data::synthetic`, the data of a dist's demo placed as the data of a home):
/// each one gives an answer, or says in `placed` what the data is short of. A placement
/// that is only read by a person drifts from the examples (12-27: eleven of twenty-eight
/// were refused on this data after their periods were moved).
#[test]
fn every_example_runs_on_the_short_synthetic_data_or_says_what_is_short() {
    let env = Env::install();
    qrp_data::synthetic::write(&env.home().join("data")).unwrap();
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    let started = mcp.call("start", json!({}));
    assert_eq!(started["isError"], false, "{started}");
    env.ok(
        "PUT",
        "/api/setup/settings",
        json!({"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1}),
    );
    let all = mcp.ok("qql_examples", json!({}));
    assert_eq!(all["data"]["first"], "2024-12-02", "{}", all["data"]);
    let examples = all["examples"].as_array().unwrap();
    assert!(examples.len() >= 25, "{}", examples.len());
    let mut refused = Vec::new();
    for example in examples {
        let name = example["name"].as_str().unwrap();
        let result = mcp.call("qql_run", json!({"query": example["query"]}));
        let text = result["content"][0]["text"].as_str().unwrap_or("");
        if result["isError"] == false {
            if example["kind"] == "fx_trial" {
                // The trade columns state their units (旧番号 1935), and the rows are of those units.
                let answer: Value = serde_json::from_str(text).unwrap();
                let columns = answer["columns"].as_array().unwrap();
                let index = |name: &str| columns.iter().position(|c| c == name).unwrap();
                assert_eq!(
                    answer["column_units"]["return"], "return_fraction",
                    "{name}"
                );
                assert_eq!(answer["column_units"]["pips"], "pips", "{name}");
                assert_eq!(answer["column_units"]["entry_time"], "time_japan", "{name}");
                assert!(answer["column_units"].get("side").is_none(), "{name}");
                for row in answer["rows"].as_array().unwrap() {
                    let value = row[index("return")].as_f64().unwrap();
                    assert!(value.abs() < 1.0, "{name}: {row}");
                    let time = row[index("entry_time")].as_str().unwrap();
                    assert!(time.ends_with("+09:00"), "{name}: {time}");
                }
            }
            continue;
        }
        // Only an example the data cannot hold is let go, and it says that it needs more data.
        if example["placed"]
            .as_str()
            .is_some_and(|p| p.contains("needs more data"))
        {
            continue;
        }
        refused.push(format!("{name}: {text}"));
    }
    assert!(refused.is_empty(), "{}", refused.join("\n"));
}

// --- Decimals read back from what was stored (studio #128) -----------------------------
//
// A number the Service writes is the shortest text of an `f64`. `serde_json`'s default reader
// reads a decimal of 16–17 digits to within one unit of the last place, so some come back one
// bit apart unless its `float_roundtrip` feature is on (the feature is off in this build: see
// `src/exact_json.rs`). A portfolio with `compare` and an `account` are made from the records
// of a Preview read back from files, so their numbers (and the digest of the result) are those
// of that reader. These tests fix how it is today: nothing in them changes a reader, a stored
// form or an expected value. They are meant to fail, in the tests that name "default reader",
// when the reader is changed (the failure is then the news: see the record in the PR).

/// Numbers of decimal form in one line of JSON text, as text.
fn decimal_tokens(line: &str) -> Vec<&str> {
    let bytes = line.as_bytes();
    let (mut tokens, mut at, mut in_string) = (Vec::new(), 0, false);
    while at < bytes.len() {
        match bytes[at] {
            b'\\' if in_string => at += 1,
            b'"' => in_string = !in_string,
            b'-' | b'0'..=b'9' if !in_string => {
                let start = at;
                while at + 1 < bytes.len()
                    && matches!(
                        bytes[at + 1],
                        b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'
                    )
                {
                    at += 1;
                }
                let token = &line[start..=at];
                if token.contains(['.', 'e', 'E']) {
                    tokens.push(token);
                }
            }
            _ => {}
        }
        at += 1;
    }
    tokens
}

/// `(numbers of decimal form, those the default reader reads to another value than the
/// nearest `f64` of their text)` in each record file of a Preview area.
fn misread_by_file(area: &std::path::Path) -> std::collections::BTreeMap<String, (usize, usize)> {
    let mut found = std::collections::BTreeMap::new();
    for entry in fs::read_dir(area).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with(".ndjson") {
            continue;
        }
        let (mut all, mut apart) = (0, 0);
        for line in fs::read_to_string(&path).unwrap().lines() {
            for token in decimal_tokens(line) {
                let read: f64 = serde_json::from_str(token).unwrap();
                let nearest: f64 = token.parse().unwrap();
                all += 1;
                apart += usize::from(read.to_bits() != nearest.to_bits());
            }
        }
        found.insert(name, (all, apart));
    }
    found
}

/// The Preview of the Strategy of these tests over the synthetic Data Plane, its area kept in
/// `area`: the records a portfolio and an account read back.
fn preview_area(data_root: &std::path::Path, sessions: &[Date], area: &std::path::Path) {
    use qrp_dsl::{ParamValue, Settings};
    use qrp_engine::{Costs, Decimal};
    use qrp_strategy::{Definition, PreviewRequest, Threshold};
    let view = DataPlane::new(data_root).open_view().unwrap();
    qrp_strategy::preview(
        &view,
        &Definition {
            chart_reads: Vec::new(),
            exit_held: None,
            selection: None,
            exit_signal: None,
            exit_threshold: None,
            declarations: DECLARATIONS.replace("$th:0.4\n", ""),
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
            from: sessions[10],
            to: sessions[sessions.len() - 1],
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
        area,
        |_| std::ops::ControlFlow::Continue(()),
    )
    .unwrap();
}

/// Closes that are long decimals (a factor of 1 + n/997 on the whole-yen closes), as an
/// adjusted price is, so that the equity and the holdings of a Preview are long decimals too.
fn long_close(k: usize, i: usize, close: f64) -> f64 {
    close * (1.0 + ((k * 13 + i * 5) % 17) as f64 / 997.0)
}

/// A text of 17 digits that the default reader reads one bit apart (as `962616.9236606464`), and
/// a short one it reads exactly.
const READ_APART: &str = "962616.9236606465";
const READ_SAME: &str = "1015.5";

/// The same text is read to another value by the default reader than by the nearest-`f64`
/// rule, and a result made from the two has another digest (`qrp_qql::digest` hashes the text
/// of the result); a short decimal is read the same by both.
#[test]
fn the_default_reader_reads_some_long_decimals_one_bit_apart_and_the_digest_follows() {
    let read = |text: &str| -> f64 { serde_json::from_str(text).unwrap() };
    let nearest = |text: &str| -> f64 { text.parse().unwrap() };
    assert_eq!(
        read(READ_SAME).to_bits(),
        nearest(READ_SAME).to_bits(),
        "a short decimal is read the same"
    );
    assert_ne!(
        read(READ_APART).to_bits(),
        nearest(READ_APART).to_bits(),
        "float_roundtrip is on in this build?"
    );
    // The text the nearest value writes is the text that was read; the other value writes its own.
    assert_eq!(format!("{}", nearest(READ_APART)), READ_APART);
    assert_ne!(format!("{}", read(READ_APART)), READ_APART);
    let digest = |value: f64| qrp_qql::digest(&json!({"final_equity": value}));
    assert_ne!(digest(read(READ_APART)), digest(nearest(READ_APART)));
    assert_eq!(digest(read(READ_SAME)), digest(nearest(READ_SAME)));
    // How many: of the first 200,000 numbers of a fixed sequence written as their shortest
    // text, those of 16 or more characters that the default reader reads apart (for the record).
    let (mut long, mut apart) = (0usize, 0usize);
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    for _ in 0..200_000 {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let text = format!("{}", (x >> 11) as f64 / (1u64 << 53) as f64 * 1.0e6);
        if text.len() >= 16 {
            long += 1;
            apart += usize::from(read(&text).to_bits() != nearest(&text).to_bits());
        }
    }
    eprintln!(
        "stored-decimals: of {long} texts of 16+ characters, read apart by the default reader: {apart}"
    );
    assert!(apart > 0);
}

/// The record files of a Preview hold decimals of 16–17 digits (equity, prices with costs) and
/// the default reader reads some of them one bit apart; the files with short decimals only
/// (fills of whole-yen prices, orders) are read exactly. The counts are printed for the record.
#[test]
fn the_records_of_a_preview_have_numbers_the_default_reader_reads_one_bit_apart() {
    let plain = {
        let env = Env::install();
        let data_root = env.home().join("data");
        let sessions = ingest(&data_root);
        let area = tempfile::tempdir().unwrap();
        preview_area(&data_root, &sessions, area.path());
        misread_by_file(area.path())
    };
    let long = {
        let env = Env::install();
        let data_root = env.home().join("data");
        let sessions = ingest_with(&data_root, long_close);
        let area = tempfile::tempdir().unwrap();
        preview_area(&data_root, &sessions, area.path());
        misread_by_file(area.path())
    };
    eprintln!(
        "stored-decimals: (decimals, read one bit apart) per file, whole-yen closes: {plain:?}"
    );
    eprintln!(
        "stored-decimals: (decimals, read one bit apart) per file, long-decimal closes: {long:?}"
    );
    let total = |counts: &std::collections::BTreeMap<String, (usize, usize)>| -> usize {
        counts.values().map(|(_, apart)| apart).sum()
    };
    assert!(total(&plain) > 0, "{plain:?}");
    assert!(total(&long) > 0, "{long:?}");
}

/// Runs `compare` (a portfolio of two runs) and an `account` of two operations over the Data
/// Plane whose closes `shape` makes, keeps them in the history, runs both again from their
/// history lines (the results are no longer at hand) and checks what the page reads: the same
/// as the history. Gives the digests of the two runs.
fn run_again_from_history(shape: fn(usize, usize, f64) -> f64) -> Vec<(&'static str, String)> {
    let env = Env::install();
    let sessions = ingest_with(&env.home().join("data"), shape);
    let mut mcp = Mcp::spawn(&env);
    mcp.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    let started = mcp.call("start", json!({}));
    assert_eq!(started["isError"], false, "{started}");
    let portfolio = |vary: bool| {
        let mut query = json!({
            "kind": "portfolio",
            "strategy": {"definition": definition()},
            "parameters": {"p": 14, "th": 0.4},
            "period": {"from": sessions[10].to_string(), "to": sessions[sessions.len() - 1].to_string()},
            "windows": {"sessions": 20, "step_sessions": 10},
            "initial_cash": 1000000,
            "settings": {"target_gross_budget_jpy": 1000000, "minimum_purchasable_lots": 1},
            "commission_rate": 0.001,
            "slippage_bps": 5,
            "select": ["*"],
        });
        if vary {
            query["compare"] = json!(true);
            query["vary"] = json!([{"name": "cash", "patches": {
                "a": {"initial_cash": 1000000},
                "b": {"initial_cash": 300000},
            }}]);
        }
        query
    };
    let one = |name: &str, priority: u32| {
        let mut sub = portfolio(false);
        let map = sub.as_object_mut().unwrap();
        for key in ["windows", "select"] {
            map.remove(key);
        }
        json!({"name": name, "priority": priority, "portfolio": sub})
    };
    let compared = mcp.ok("qql_run", json!({"query": portfolio(true)}));
    let account = mcp.ok(
        "qql_run",
        json!({"query": {
            "kind": "account", "cash": 2000000, "share": "fixed",
            "operations": [one("first", 1), one("second", 2)],
        }}),
    );
    assert_eq!(account["kind"], "account", "{account}");
    assert!(compared["compare"].is_array(), "compare missing");
    // Newer runs push both out of the few kept in memory.
    for from in 11..=22 {
        let query = json!({
            "kind": "search",
            "period": {"from": sessions[from].to_string(), "to": sessions[sessions.len() - 1].to_string()},
            "let": {"r5": "pct_change(s.adj_close, 5)"},
            "measure": {"xr": "fwd_excess(3)"},
            "group_by": ["bucket(r5, 2)"],
            "agg": {"n": "count()", "q": "daily_mean(xr)"},
        });
        env.ok("POST", "/api/qql/run", json!({"query": query}));
    }
    let mut digests = Vec::new();
    for (name, first) in [("compare", &compared), ("account", &account)] {
        digests.push((name, first["result_digest"].as_str().unwrap().to_owned()));
        let run = first["run_id"].as_str().unwrap();
        let again = env.ok("GET", &format!("/api/qql/runs/{run}"), Value::Null);
        assert_eq!(again["same_as_history"], true, "{name}: {again}");
        assert_eq!(again["result_digest"], first["result_digest"], "{name}");
        assert_eq!(
            again["history"]["result_digest"], first["result_digest"],
            "{name}"
        );
    }
    // What the two read back is the same again, to the last digit the answers carry.
    let again = env.ok(
        "GET",
        &format!("/api/qql/runs/{}", compared["run_id"].as_str().unwrap()),
        Value::Null,
    );
    assert_eq!(again["result"]["compare"], compared["compare"]);
    let again = env.ok(
        "GET",
        &format!("/api/qql/runs/{}", account["run_id"].as_str().unwrap()),
        Value::Null,
    );
    assert_eq!(again["result"]["operations"], account["operations"]);
    digests
}

/// A compare and an account run again from the history are the same as the history, over closes
/// of whole yen (every number read back is exact) and over closes of long decimals (some are not).
/// The digests are printed for the record; the same two runs give other digests in a build with
/// `float_roundtrip` (see the record of the PR).
#[test]
fn a_compare_and_an_account_run_again_from_the_history_are_the_same_as_history() {
    let plain = run_again_from_history(|_, _, close| close);
    let long = run_again_from_history(long_close);
    eprintln!("stored-decimals: digests, whole-yen closes: {plain:?}");
    eprintln!("stored-decimals: digests, long-decimal closes: {long:?}");
}
