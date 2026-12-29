//! The 分析指標 HTTP API end to end: a dist (binary and a stand-in built screen) is
//! installed into a temporary `QRP_HOME` and started; a small Data Plane is ingested into
//! its data root through `qrp-data`, as the Worker's fetch would.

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

    /// A request as the screen sends it; the status and the JSON body.
    fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(60)))
            .unwrap();
        let (headers, body) = match body {
            Some(body) => ("Content-Type: application/json\r\n", body.to_string()),
            None => ("", String::new()),
        };
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.port,
            body.len()
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, serde_json::from_str(body).unwrap())
    }

    fn ok(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, value) = self.call(method, path, body);
        assert!(
            (200..300).contains(&status),
            "{method} {path}: {status} {value}"
        );
        value
    }

    fn refused(&self, method: &str, path: &str, body: Value, status: u16, code: &str) {
        let (got, value) = self.call(method, path, Some(body));
        assert_eq!(
            (got, value["error"]["code"].as_str()),
            (status, Some(code)),
            "{value}"
        );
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

/// Weekday sessions of 2024-01-01..=2024-02-29; three instruments priced and classified
/// every session, with closes that rise and fall.
fn ingest(data_root: &std::path::Path) -> Vec<Date> {
    let mut calendar = Vec::new();
    let mut d = Date::parse("2024-01-01").unwrap();
    while d <= Date::parse("2024-02-29").unwrap() {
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
        for (i, code) in ["72030", "67580", "99840"].iter().enumerate() {
            let close = 1000.0 + (i * 100) as f64 + ((k * 7 + i * 3) % 11) as f64 * 10.0;
            bars.push(
                json!({"Date": session.to_string(), "Code": code, "O": close,
                             "H": close, "L": close, "C": close, "Vo": 1000.0, "AdjFactor": 1.0}),
            );
            master.push(
                json!({"Date": session.to_string(), "Code": code, "CoName": format!("会社{i}"),
                               "S33": if i == 2 { "5250" } else { "3700" }, "S33Nm": "業種",
                               "Mkt": "0111", "ProdCat": "011"}),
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

const RSI: &str = "$p:14
input primary c: equity_bar
100 - 100 / (1 + wilder_mean(clip(difference(c.close), 0, 100000), $p, start=\"2024-01-02T00:00:00Z\")
  / wilder_mean(clip(-difference(c.close), 0, 100000), $p, start=\"2024-01-02T00:00:00Z\"))";

#[test]
fn edit_preview_save_revisit_and_hide() {
    let env = Env::start();
    let sessions = ingest(&env.data_root());
    let (from, to) = (
        sessions[1].to_string(),
        sessions[sessions.len() - 1].to_string(),
    );

    // Help and analysis for the editor.
    let help = env.ok("GET", "/api/features/help", None);
    assert_eq!(help["functions"].as_array().unwrap().len(), 57);
    assert_eq!(help["interfaces"][0]["interface_id"], "equity_bar");
    // `?lang=en` gives the texts in English (旧Issue 2242); `ja` is what there is without it.
    let japanese = env.ok("GET", "/api/features/help?lang=ja", None);
    assert_eq!(japanese, help);
    let english = env.ok("GET", "/api/features/help?lang=en", None);
    assert_eq!(english["functions"].as_array().unwrap().len(), 57);
    assert_eq!(
        english["functions"][0]["name"],
        help["functions"][0]["name"]
    );
    assert_eq!(english["functions"][0]["summary"], "Absolute value");
    assert_eq!(help["functions"][0]["summary"], "絶対値");
    assert_eq!(
        english["interfaces"][0]["label"],
        "Japanese stocks, daily bars"
    );
    assert_eq!(english["interfaces"][0]["fields"][3]["name"], "close");
    assert_eq!(english["interfaces"][0]["fields"][3]["label"], "Close");
    assert_eq!(
        english["interfaces"][0]["fields"][3]["unit"],
        help["interfaces"][0]["fields"][3]["unit"]
    );
    assert_eq!(
        english["script"], help["script"],
        "the script reference is not translated"
    );
    env.refused(
        "GET",
        "/api/features/help?lang=fr",
        json!(null),
        400,
        "INVALID_LANG",
    );
    let analysis = env.ok(
        "POST",
        "/api/features/analyze",
        Some(json!({"source": "input primary c: equity_bar\nc.close + c.volume"})),
    );
    assert_eq!(analysis["diagnostics"][0]["code"], "DSL_UNIT_MISMATCH");
    assert!(analysis["diagnostics"][0]["span"]["end"].as_u64().unwrap() > 0);
    let analysis = env.ok(
        "POST",
        "/api/features/analyze",
        Some(json!({"source": RSI})),
    );
    assert_eq!(analysis["diagnostics"], json!([]));
    assert_eq!(analysis["output"]["scope"], "Instrument");
    assert_eq!(analysis["parameters"][0]["name"], "p");
    assert_eq!(analysis["fields"], json!(["c.close"]));

    // A Feature does not use the Settings (the buying rules): no Settings are needed.
    let context = env.ok("GET", "/api/features/context", None);
    assert_eq!(context["settings"], Value::Null);
    assert_eq!(context["context"]["default_instrument"], "JP_6758");
    let request = json!({"source": RSI, "parameters": {"p": 14}, "from": from, "to": to,
                         "target": {"kind": "instrument", "id": "JP_7203"}});
    assert_eq!(
        context["context"]["instruments"].as_array().unwrap().len(),
        3
    );
    assert_eq!(
        context["context"]["sessions"].as_array().unwrap().len(),
        sessions.len()
    );

    // Preview of the entered source.
    let preview = env.ok("POST", "/api/features/preview", Some(request.clone()));
    let points = preview["points"].as_array().unwrap();
    assert_eq!(points.len(), sessions.len() - 1);
    assert_eq!(points[0]["reason"], "INCOMPLETE_PREFIX");
    assert_eq!(points[0]["available_time"], format!("{from}T09:00:00Z"));
    let value = points.last().unwrap()["value"].as_f64().unwrap();
    assert!((0.0..=100.0).contains(&value), "{value}");
    assert_eq!(
        preview["source_close"].as_array().unwrap().len(),
        points.len()
    );
    assert_eq!(preview["range_hint"]["first_output_day"], from);
    assert_eq!(preview["output"]["scope"], "Instrument");
    assert_eq!(preview["saved"], Value::Null);
    // Another parameter value changes the values; a wrong target kind is refused.
    let other = env.ok(
        "POST",
        "/api/features/preview",
        Some(
            json!({"source": RSI, "parameters": {"p": 5}, "from": from, "to": to,
                    "target": {"kind": "instrument", "id": "JP_7203"}}),
        ),
    );
    assert_ne!(other["points"], preview["points"]);
    env.refused(
        "POST",
        "/api/features/preview",
        json!({"source": RSI, "from": from, "to": to, "target": {"kind": "market"}}),
        400,
        "DSL_OUTPUT_SCOPE_MISMATCH",
    );
    env.refused(
        "POST",
        "/api/features/preview",
        json!({"source": "input primary c: equity_bar\nrolling_mean(c.close, 5)",
               "from": "2024-01-02", "to": to,
               "target": {"kind": "instrument", "id": "JP_7203"}}),
        400,
        "DSL_INSUFFICIENT_HISTORY",
    );

    // Save needs the confirmation and a checked source; versions append.
    let save = json!({"name": "RSI 14", "description": "Wilder RSI", "purpose": "逆張り",
                      "source": RSI});
    env.refused(
        "POST",
        "/api/features",
        save.clone(),
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
    );
    let mut confirmed = save.clone();
    confirmed["human_confirmed"] = json!(true);
    let mut adjusted = confirmed.clone();
    adjusted["source"] = json!("input primary c: equity_bar\nc.adj_close");
    env.refused(
        "POST",
        "/api/features",
        adjusted,
        400,
        "DSL_ADJUSTED_SCALE_OUTPUT",
    );
    let created = env.ok("POST", "/api/features", Some(confirmed.clone()));
    assert_eq!(created["version"], 1);
    let id = created["feature_id"].as_str().unwrap().to_owned();
    let mut next = confirmed.clone();
    next["feature_id"] = json!(id);
    next["source"] = json!(RSI.replace("$p:14", "$p:9"));
    assert_eq!(env.ok("POST", "/api/features", Some(next))["version"], 2);
    let mut unknown = confirmed.clone();
    unknown["feature_id"] = json!("f999");
    env.refused("POST", "/api/features", unknown, 404, "FEATURE_NOT_FOUND");

    // Revisit: the list and the saved version's Preview.
    let list = env.ok("GET", "/api/features", None);
    let versions = list["features"][0]["versions"].as_array().unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0]["name"], "RSI 14");
    assert_eq!(versions[0]["source"], RSI);
    assert_eq!(versions[0]["hidden"], false);
    let saved = env.ok(
        "POST",
        "/api/features/preview",
        Some(
            json!({"feature_id": id, "version": 1, "parameters": {"p": 14}, "from": from,
                    "to": to, "target": {"kind": "instrument", "id": "JP_7203"}}),
        ),
    );
    assert_eq!(saved["points"], preview["points"]);
    assert_eq!(saved["saved"]["version"], 1);
    env.refused(
        "POST",
        "/api/features/preview",
        json!({"feature_id": id, "version": 7, "from": from, "to": to,
               "target": {"kind": "instrument", "id": "JP_7203"}}),
        404,
        "FEATURE_NOT_FOUND",
    );

    // A Market aggregation and its selected day's detail.
    let market = json!({"source": "input primary c: equity_bar\ninput s: sector33\ngroup_mean(pct_change(c.close), s)",
                        "from": from, "to": to, "target": {"kind": "group", "id": "3700"}});
    let grouped = env.ok("POST", "/api/features/preview", Some(market.clone()));
    let last = grouped["points"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(
        (last["admitted"].as_u64(), last["excluded"].as_u64()),
        (Some(2), Some(0))
    );
    let mut detail_request = market.clone();
    detail_request["day"] = json!(to);
    let detail = env.ok(
        "POST",
        "/api/features/preview/evidence",
        Some(detail_request),
    );
    assert_eq!(detail["members"].as_array().unwrap().len(), 2);
    assert_eq!(detail["members"][0]["group_key"], "3700");
    assert_eq!(detail["admitted"], 2);

    // Hide is not a deletion: the version stays, flagged.
    env.ok(
        "POST",
        &format!("/api/features/{id}/versions/1/hide"),
        Some(json!({})),
    );
    let list = env.ok("GET", "/api/features", None);
    assert_eq!(list["features"][0]["versions"][0]["hidden"], true);
    assert_eq!(list["features"][0]["versions"][1]["hidden"], false);
    env.refused(
        "POST",
        &format!("/api/features/{id}/versions/9/hide"),
        json!({}),
        404,
        "FEATURE_NOT_FOUND",
    );
    // Previews leave one structured log line each.
    let log = fs::read_to_string(env.dir.path().join("home/logs/service.log")).unwrap();
    assert!(log.contains(r#""event":"feature_preview""#), "{log}");
    assert!(log.contains(r#""peak_rss_bytes":"#), "{log}");
}
