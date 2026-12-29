//! Gateway なしで確かめられる、標準入出力の振る舞い(接続先は誰も待ち受けていないポート)。

mod common;

use std::time::Duration;

use common::{Proc, hello};
use serde_json::{Value, json};

const T: Duration = Duration::from_secs(10);

#[test]
fn hello_spec_and_stage_checks() {
    let mut p = Proc::start(&["--port", "7497", "--startup-wait-secs", "0"]);
    // hello は Gateway につながらなくても即返す(接続はバックグラウンド)。
    let t0 = std::time::Instant::now();
    let r = p.call("hello", hello(1), T);
    assert!(
        t0.elapsed() < Duration::from_secs(5),
        "hello が接続を待っている"
    );
    assert_eq!(r["result"]["protocol"], "0.1");
    let id = r["result"]["instance"]["id"].as_str().unwrap().to_string();
    assert!(
        r["result"]["instance"]["started_at"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );
    assert!(r["result"]["now"].as_str().unwrap().ends_with('Z'));
    // プロセスごとに instance.id が新しい
    let mut other = Proc::start(&["--port", "7497", "--startup-wait-secs", "0"]);
    let r2 = other.call("hello", hello(1), T);
    assert_ne!(r2["result"]["instance"]["id"].as_str().unwrap(), id);
    assert_eq!(r["result"]["provider"]["name"], "ibkr");

    // つながらない間は、層2の DOWN(再試行する)を通知する。
    let down = p.wait_event(T, |e| {
        e["event"] == "session" && e["data"]["state"] == "DOWN"
    });
    assert_eq!(down["data"]["layer"], 2);
    assert_eq!(down["data"]["retryable"], true);
    assert_eq!(down["epoch"], "e1");

    let spec = p.call("spec", json!({}), T);
    let place = &spec["result"]["features"]["orders.place"];
    assert_eq!(place["order_types"][0]["kind"], "LIMIT");
    assert_eq!(place["idempotency"], "order_ref");
    assert_eq!(place["order_types"][0]["venue"], "EXCHANGE");
    assert!(spec["result"]["features"]["accounts.list"]["note"].is_string());
    let conn = &spec["result"]["connection"];
    assert_eq!(conn["reauth"]["every"], "weekly");
    assert_eq!(conn["reauth"]["human"], true);
    let limits = &spec["result"]["limits"];
    for key in ["open_orders", "session_idle_s", "events_per_s"] {
        assert!(limits[key].is_number(), "limits.{key}");
    }

    // 段階1では書き込みは READ_ONLY_STAGE。
    let order = json!({"client_id": "c1", "instrument": {"market": "JP", "symbol": "7203"}, "side": "BUY", "quantity": "100",
        "order_type": {"kind": "LIMIT", "session": "REGULAR", "valid": "DAY", "limit_price": "1000"}});
    let r = p.call("orders.place", order.clone(), T);
    assert_eq!(r["error"]["code"], "READ_ONLY_STAGE");
    assert_eq!(r["error"]["retryable"], false);
    let r = p.call("orders.cancel", json!({"client_id": "c1"}), T);
    assert_eq!(r["error"]["code"], "READ_ONLY_STAGE");

    // Gateway につながっていない間は NOT_READY(黙って溜めない)。
    let r = p.call("x-ibkr.orders.whatif", order, T);
    assert_eq!(r["error"]["code"], "NOT_READY");
    assert_eq!(r["error"]["retryable"], true);
    assert_eq!(r["error"]["detail"]["retry_after_ms"], 1000);

    let r = p.call("no.such.method", json!({}), T);
    assert_eq!(r["error"]["code"], "METHOD_NOT_FOUND");
    assert_eq!(p.close_and_wait(), Some(0), "標準入力のEOFで終わる");
}

#[test]
fn protocol_mismatch_and_stage_zero_reads() {
    let mut p = Proc::start(&["--port", "7497"]);
    let r = p.call(
        "hello",
        json!({"protocol": {"min": "1.0", "max": "1.2"}, "client": {"name": "t", "version": "0"}, "stage": 0}),
        T,
    );
    assert_eq!(r["error"]["code"], "PROTOCOL_MISMATCH");
    let r = p.call("hello", hello(0), T);
    assert!(r["result"].is_object());
    let r = p.call("account.balance", json!({}), T);
    assert_eq!(r["error"]["code"], "STAGE_TOO_LOW");
}

#[test]
fn live_endpoints_are_refused_at_startup() {
    for port in ["4001", "7496", "5000"] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_qrp-provider-ibkr"))
            .args(["--port", port])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "port {port}");
        assert!(out.stdout.is_empty());
    }
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_qrp-provider-ibkr"))
        .args(["--host", "192.168.1.10"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

/// 同梱の宣言ファイルの形(QRP 側の読み込みと同じ規則): spawn は `command` の `{名前}` が `params` に宣言され、
/// attach(uds)は `command` も `params` も持たない。
#[test]
fn the_declaration_files_have_the_documented_shape() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |path: &str| -> Value {
        serde_json::from_str(&std::fs::read_to_string(dir.join(path)).unwrap()).unwrap()
    };

    let spawn = read("provider.json");
    let params: Vec<&str> = spawn["params"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    for p in spawn["params"].as_array().unwrap() {
        assert!(["text", "host", "port", "int", "choice"].contains(&p["kind"].as_str().unwrap()));
    }
    let command = spawn["command"].as_array().unwrap();
    let used: Vec<&str> = command
        .iter()
        .filter_map(|a| a.as_str())
        .filter_map(|a| a.strip_prefix('{').and_then(|a| a.strip_suffix('}')))
        .collect();
    assert_eq!(
        used, params,
        "command の {{名前}} は params に宣言した順で全部使う"
    );
    assert_eq!(spawn["protocol"], json!({"min": "0.1", "max": "0.1"}));

    let attach = read("attach/provider.json");
    assert_eq!(attach["transport"]["kind"], "uds");
    assert!(
        attach["transport"]["path"]
            .as_str()
            .unwrap()
            .ends_with("/ibkr.sock")
    );
    assert!(attach.get("command").is_none() && attach.get("params").is_none());
    assert_eq!(attach["name"], spawn["name"]);
    assert_eq!(attach["version"], spawn["version"]);
    // 版は Cargo.toml と同じ
    let cargo = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    assert!(cargo.contains(&format!(
        "version = \"{}\"",
        spawn["version"].as_str().unwrap()
    )));
}

/// Gateway が「つながるが何も返さない」状態でも、spawn の `hello` は即返る(接続は `hello` のあとに始まる)。
#[test]
fn hello_returns_at_once_while_the_gateway_connection_is_stuck() {
    let silent = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = silent.local_addr().unwrap().port().to_string();
    let held = std::thread::spawn(move || {
        let mut conns = Vec::new();
        for c in silent.incoming().take(3).flatten() {
            conns.push(c);
        }
        std::thread::sleep(Duration::from_secs(15));
    });
    let mut p = Proc::start(&["--allow-live", "--port", &port, "--startup-wait-secs", "0"]);
    // プロセスの起動を待ってから測る(新しいバイナリの初回起動の遅さは、hello の応答とは別)
    std::thread::sleep(Duration::from_millis(1500));
    let t0 = std::time::Instant::now();
    let r = p.call("hello", hello(1), T);
    let took = t0.elapsed();
    assert!(r["result"]["instance"]["id"].is_string());
    assert!(
        took < Duration::from_secs(1),
        "hello が接続を待っている: {took:?}"
    );
    // 接続のハンドシェイクが進んでいる間も、ping には即答える
    let t1 = std::time::Instant::now();
    p.call("ping", json!({}), T);
    assert!(t1.elapsed() < Duration::from_secs(1));
    drop(p);
    drop(held);
}
