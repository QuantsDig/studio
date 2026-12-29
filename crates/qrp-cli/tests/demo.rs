//! The synthetic demo end to end (docs/spec/runtime.md §1.6): a dist carrying `demo/` is
//! installed into a temporary `QRP_HOME` and the Service started; what the screens read, what
//! is refused meanwhile, the switch, and an update of an existing home.

#[path = "common/consent.rs"]
mod consent;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

mod common;
use common::script_form;

struct Env {
    dir: TempDir,
    port: u16,
}

impl Env {
    fn new() -> Env {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        Env {
            dir: consent::agreed_home(),
            port,
        }
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn data_root(&self) -> PathBuf {
        self.home().join("data")
    }

    fn dist(&self, build_id: &str, demo: bool) -> PathBuf {
        let dist = self.dir.path().join(format!("dist-{build_id}"));
        fs::create_dir_all(dist.join("web")).unwrap();
        fs::write(dist.join("web/index.html"), "<html></html>").unwrap();
        fs::copy(
            env!("CARGO_BIN_EXE_quantsdig"),
            dist.join(format!("quantsdig{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
        fs::write(dist.join("BUILD_ID"), format!("{build_id}\n")).unwrap();
        if demo {
            let dest = dist.join("demo");
            fs::create_dir(&dest).unwrap();
            qrp_data::synthetic::write(&dest).unwrap();
        }
        dist
    }

    fn qrp(&self, args: &[&str]) -> Output {
        let binary = self
            .home()
            .join("releases")
            .join(
                fs::read_to_string(self.home().join("current"))
                    .map(|id| id.trim().to_owned())
                    .unwrap_or_default(),
            )
            .join(format!("quantsdig{}", std::env::consts::EXE_SUFFIX));
        let binary = if binary.is_file() {
            binary
        } else {
            PathBuf::from(env!("CARGO_BIN_EXE_quantsdig"))
        };
        let output = Command::new(binary)
            .args(args)
            .env("QRP_HOME", self.home())
            .env("QRP_PORT", self.port.to_string())
            .output()
            .unwrap();
        // What the Service said before it ended, where it did (a start that fails says only that
        // it exited): the last of its log.
        let log = fs::read_to_string(self.home().join("logs/service.log")).unwrap_or_default();
        let tail: String = log
            .chars()
            .rev()
            .take(2_000)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        assert!(
            output.status.success(),
            "qrp {args:?}: {}{}\nservice.log (the last 2000 characters): {tail}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    fn install(&self, dist: &Path) {
        self.qrp(&["install", dist.to_str().unwrap()]);
    }

    /// `(status, body)` of an API request.
    fn api(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).unwrap();
        let text = body.map(|b| script_form(b).to_string()).unwrap_or_default();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, serde_json::from_str(body).unwrap_or(Value::Null))
    }

    fn code(&self, path: &str, body: Value) -> String {
        let (status, answer) = self.api("POST", path, Some(body));
        assert_eq!(status, 409, "{path}: {answer}");
        answer["error"]["code"].as_str().unwrap().to_owned()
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

fn strategy() -> Value {
    json!({
        "declarations": "import primary jquants.equity.daily as s",
        "filter": null,
        "entry": "linear_score(pct_change(s.adj_close, 5), 0, 0.1)",
        "exit": "position.bars_held >= 5",
        "entry_threshold": 0.5,
        "name": "demo",
        "description": "",
        "human_confirmed": true,
    })
}

#[test]
fn a_first_install_reads_the_demo_until_the_switch_and_keeps_the_definitions() {
    let env = Env::new();
    env.install(&env.dist("a", true));
    assert!(!env.home().join("releases/a/demo").exists());
    env.qrp(&["start"]);

    // The data settings say what the real Data Plane holds; the screens read the demo.
    let (_, setup) = env.api("GET", "/api/setup", None);
    assert_eq!(setup["demo"], true);
    assert_eq!(setup["jquants"]["coverage"], Value::Null);
    assert_eq!(setup["settings"]["minimum_purchasable_lots"], 1);
    let (_, context) = env.api("GET", "/api/features/context", None);
    assert_eq!(context["demo"], true);
    assert_eq!(context["context"]["first"], "2024-12-02");

    // A Preview runs; its state stays out of the real data root's derived store.
    let (status, saved) = env.api("POST", "/api/strategies", Some(strategy()));
    assert_eq!(status, 200, "{saved}");
    let (status, _) = env.api(
        "POST",
        "/api/strategies/preview",
        Some(json!({
            "strategy_id": saved["strategy_id"], "version": saved["version"], "parameters": {},
            "from": "2026-01-05", "to": "2026-10-30", "initial_cash": "1000000",
            "commission_rate": 0, "slippage_bps": 10,
            "target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1, "budget_follows_cash": false, "max_positions": null,
        })),
    );
    assert_eq!(status, 200);

    // What would leave records of the demo behind is refused.
    assert_eq!(
        env.code(
            "/api/tradings",
            json!({"strategy_id": saved["strategy_id"], "version": saved["version"],
                   "parameters": {}, "from": "2026-10-30", "initial_cash": "1000000",
                   "commission_rate": 0, "slippage_bps": 10, "human_confirmed": true,
                   "target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": 1, "budget_follows_cash": false, "max_positions": null})
        ),
        "DEMO_ACTIVE"
    );
    assert_eq!(env.code("/api/qql/run", json!({})), "DEMO_ACTIVE");
    // The plan of a query writes nothing, so it is answered: a query can be checked here.
    let (_, plan) = env.api(
        "POST",
        "/api/qql/run",
        Some(json!({"explain": true, "query": {"kind": "search"}})),
    );
    assert_ne!(plan["error"]["code"], "DEMO_ACTIVE", "{plan}");
    let (_, plan) = env.api(
        "POST",
        "/api/qql/run",
        Some(json!({"explain": false, "query": {"kind": "search"}})),
    );
    assert_eq!(plan["error"]["code"], "DEMO_ACTIVE", "{plan}");

    // Real days arrive beside the demo; the switch needs a confirmation.
    qrp_data::synthetic::write(&env.data_root()).unwrap();
    let (status, _) = env.api("POST", "/api/setup/demo/finish", Some(json!({})));
    assert_eq!(status, 400);
    let (status, _) = env.api(
        "POST",
        "/api/setup/demo/finish",
        Some(json!({"human_confirmed": true})),
    );
    assert_eq!(status, 200);
    let (_, setup) = env.api("GET", "/api/setup", None);
    assert_eq!(setup["demo"], false);
    assert!(setup["jquants"]["coverage"].is_object());
    assert_eq!(
        env.code("/api/setup/demo/finish", json!({"human_confirmed": true})),
        "DEMO_NOT_ACTIVE"
    );
    let (status, answer) = env.api("POST", "/api/qql/run", Some(json!({})));
    assert_ne!(answer["error"]["code"], "DEMO_ACTIVE", "{status}");

    // The definitions stay; the demo's files go at the next start.
    env.qrp(&["stop"]);
    env.qrp(&["start"]);
    assert!(!env.data_root().join("demo").exists());
    let (_, list) = env.api("GET", "/api/strategies", None);
    assert_eq!(list["strategies"].as_array().unwrap().len(), 1);
}

#[test]
fn the_demo_is_left_without_any_real_data_and_its_files_go_at_the_next_start() {
    let env = Env::new();
    env.install(&env.dist("a", true));
    env.qrp(&["start"]);
    let (_, setup) = env.api("GET", "/api/setup", None);
    assert_eq!(setup["demo"], true);
    let (status, _) = env.api("POST", "/api/setup/demo/finish", Some(json!({})));
    assert_eq!(status, 400);
    let (status, answer) = env.api(
        "POST",
        "/api/setup/demo/finish",
        Some(json!({"human_confirmed": true})),
    );
    assert_eq!((status, &answer["demo"]), (200, &json!(false)));
    let (_, setup) = env.api("GET", "/api/setup", None);
    assert_eq!(setup["demo"], false);
    assert_eq!(setup["jquants"]["coverage"], Value::Null);
    env.qrp(&["stop"]);
    env.qrp(&["start"]);
    assert!(!env.data_root().join("demo").exists());
}

#[test]
fn an_update_of_an_existing_home_places_no_demo() {
    let env = Env::new();
    env.install(&env.dist("a", false));
    env.qrp(&["update", env.dist("b", true).to_str().unwrap()]);
    assert!(!env.data_root().join("demo").exists());
    assert!(!env.home().join("releases/b/demo").exists());
    env.qrp(&["start"]);
    let (_, setup) = env.api("GET", "/api/setup", None);
    assert_eq!(setup["demo"], false);
    assert_eq!(setup["settings"], Value::Null);
}

/// The currency examples of `qql_examples`, copied as they are while the demo is on, run on the
/// bars the demo holds (31 days of its pairs), not on three years of a real pair that end
/// before them (旧番号 2134: the first run of a new reader found 0 bars), also when they are asked for
/// at once after the start, while the history is being taken in (旧番号 2156); and each has trades.
#[test]
fn the_currency_examples_run_on_the_bars_of_the_demo_as_they_are() {
    let env = Env::new();
    env.install(&env.dist("a", true));
    env.qrp(&["start"]);
    let began = std::time::Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_quantsdig"))
        .arg("mcp")
        .env("QRP_HOME", env.home())
        .env("QRP_PORT", env.port.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut id = 0;
    let mut call = |method: &str, params: Value| -> Value {
        id += 1;
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
        )
        .unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()["result"].clone()
    };
    call(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    let examples = call(
        "tools/call",
        json!({"name": "qql_examples", "arguments": {}}),
    );
    let examples: Value =
        serde_json::from_str(examples["content"][0]["text"].as_str().unwrap()).unwrap();
    let mut ran = 0;
    let mut last_query = None;
    for example in examples["examples"].as_array().unwrap() {
        let name = example["name"].as_str().unwrap();
        let kind = example["kind"].as_str().unwrap();
        if !kind.starts_with("fx_") {
            continue;
        }
        if !["fx_trial", "fx_trial_vary"].contains(&kind) {
            // The demo refuses these (DEMO_ACTIVE), and the example says so.
            assert!(
                example["placed"].as_str().unwrap().contains("DEMO_ACTIVE"),
                "{name}"
            );
            continue;
        }
        // The period is the days the pair holds, not the example's three years.
        assert!(
            example["query"]["from"].as_str().unwrap() >= "2026-01-01",
            "{name}: {}",
            example["query"]
        );
        // A run waits while the pair's history is being taken in (503 FX_HISTORY_STARTING),
        // and the refusal says so in English too.
        let (result, text) = loop {
            let result = call(
                "tools/call",
                json!({"name": "qql_run", "arguments": {"query": example["query"]}}),
            );
            let text = result["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            if !text.contains("FX_HISTORY_STARTING") {
                break (result, text);
            }
            assert!(
                text.contains("is being taken in")
                    && text.contains("neither an empty result nor a success")
                    && text.contains("準備中です"),
                "{text}"
            );
            assert!(
                began.elapsed().as_secs() < 180,
                "the history did not end: {text}"
            );
            std::thread::sleep(std::time::Duration::from_millis(500));
        };
        assert_eq!(result["isError"], false, "{name}: {text}");
        let answer: Value = serde_json::from_str(&text).unwrap();
        // The bars of the pair are in the period.
        let rows = answer["fx_data"]["pairs"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| vec![answer["fx_data"].clone()]);
        assert!(
            rows.iter().any(|row| row["last_stored_bar"].is_string()),
            "{name}: no bar found in the period of the example: {}",
            answer["fx_data"]
        );
        // The example has trades: the 200-bar average of the RSI examples is in the bars.
        let trades = match kind {
            "fx_trial" => answer["total_rows"].as_u64().unwrap(),
            _ => answer["runs"]["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row[3].as_u64().unwrap())
                .sum(),
        };
        assert!(trades > 0, "{name}: no trade in the demo's days: {answer}");
        ran += 1;
        last_query = Some(example["query"].clone());
    }
    assert_eq!(ran, 3);
    // A query without `to` is told in English too.
    let mut query = last_query.unwrap();
    query.as_object_mut().unwrap().remove("to");
    let result = call(
        "tools/call",
        json!({"name": "qql_run", "arguments": {"query": query}}),
    );
    let text = result["content"][0]["text"].as_str().unwrap_or("");
    assert_eq!(result["isError"], true, "{text}");
    assert!(
        text.contains("`to` is `YYYY-MM-DD`") && text.contains("required"),
        "{text}"
    );
    drop(child.stdin.take());
    let _ = child.wait();
}
