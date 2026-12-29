//! The data settings HTTP API end to end: a dist (binary and a stand-in built screen) is
//! installed into a temporary `QRP_HOME` and started with the test-only provider overrides
//! pointing at local J-Quants / 日本銀行 stand-ins.

#[path = "common/consent.rs"]
mod consent;

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;

/// A local HTTP server answering `GET <path>?<query>` from a table keyed by the path and the
/// query without `api_key`; anything else is a 404. It records every request head.
struct Mock {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Mock {
    fn start(routes: HashMap<String, (u16, String)>) -> Mock {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    head.extend_from_slice(&buf[..n]);
                }
                let head = String::from_utf8(head).unwrap();
                let target = head.split(' ').nth(1).unwrap_or_default().to_owned();
                log.lock().unwrap().push(head);
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                let query: Vec<&str> = query
                    .split('&')
                    .filter(|p| !p.starts_with("api_key="))
                    .collect();
                let key = format!("{}?{}", path.trim_start_matches('/'), query.join("&"));
                let (status, body) = routes.get(&key).cloned().unwrap_or_else(|| {
                    // A plan that does not serve the weekly trading by type of investor.
                    if key.starts_with("equities/investor-types?") {
                        (403, "not in your plan".to_owned())
                    } else {
                        (404, format!("no route {key}"))
                    }
                });
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Mock { base, requests }
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

fn jquants_mock() -> Mock {
    let bar = |date: &str, code: &str, close: f64| {
        json!({"Date": date, "Code": code, "O": close, "H": close, "L": close, "C": close,
               "Vo": 1000.0, "AdjFactor": 1.0})
    };
    let master = |date: &str, code: &str| {
        json!({"Date": date, "Code": code, "CoName": "銘柄", "S33": "3700",
               "S33Nm": "輸送用機器", "Mkt": "0111", "ProdCat": "011"})
    };
    let routes = [
        (
            "equities/bars/daily?code=72030&from=1900-01-01&to=1900-01-01",
            400,
            json!({"message": "Your subscription covers the following dates: 2024-01-01 ~ 2024-01-05."}),
        ),
        (
            "markets/calendar?from=2024-01-04&to=2024-01-05",
            200,
            json!({"data": [{"Date": "2024-01-04", "HolDiv": "1"}, {"Date": "2024-01-05", "HolDiv": "1"}]}),
        ),
        (
            "equities/bars/daily?date=2024-01-04",
            200,
            json!({"data": [bar("2024-01-04", "72030", 100.0), bar("2024-01-04", "67580", 200.0)]}),
        ),
        (
            "equities/bars/daily?date=2024-01-05",
            200,
            json!({"data": [bar("2024-01-05", "72030", 101.0)]}),
        ),
        (
            "equities/master?date=2024-01-04",
            200,
            json!({"data": [master("2024-01-04", "72030"), master("2024-01-04", "67580")]}),
        ),
        (
            "equities/master?date=2024-01-05",
            200,
            json!({"data": [master("2024-01-05", "72030")]}),
        ),
        (
            "indices/bars/daily/topix?from=2024-01-04&to=2024-01-05",
            403,
            json!({"message": "This API is not available on your subscription."}),
        ),
        (
            "equities/valuation?date=2024-01-04",
            200,
            json!({"data": [{"Date": "2024-01-04", "Code": "72030", "MktCap": 45_000_000.0}]}),
        ),
        (
            "equities/valuation?date=2024-01-05",
            200,
            json!({"data": []}),
        ),
        // A plan below Standard: each is refused once and not asked for the next day.
        (
            "markets/margin-interest?date=2024-01-04",
            403,
            json!({"message": "This API is not available on your subscription."}),
        ),
        (
            "markets/margin-interest?published_date=2024-01-04",
            403,
            json!({"message": "This API is not available on your subscription."}),
        ),
        (
            "markets/short-ratio?date=2024-01-04",
            403,
            json!({"message": "This API is not available on your subscription."}),
        ),
        (
            "markets/short-sale-report?disc_date=2024-01-04",
            403,
            json!({"message": "This API is not available on your subscription."}),
        ),
        (
            "markets/margin-alert?date=2024-01-04",
            403,
            json!({"message": "This API is not available on your subscription."}),
        ),
        (
            "indices/bars/daily?date=2024-01-04",
            403,
            json!({"message": "This API is not available on your subscription."}),
        ),
        ("fins/summary?date=2024-01-04", 200, json!({"data": []})),
        ("fins/summary?date=2024-01-05", 200, json!({"data": []})),
        (
            "fins/earnings-date?date=2024-01-04",
            200,
            json!({"data": []}),
        ),
        (
            "fins/earnings-date?date=2024-01-05",
            200,
            json!({"data": []}),
        ),
    ];
    Mock::start(
        routes
            .into_iter()
            .map(|(key, status, body)| (key.to_owned(), (status, body.to_string())))
            .collect(),
    )
}

/// The months `YYYYMM` of 40 days before today (JST) and of today: the 日本銀行 check's
/// request. And the day 3 days before today, the latest day the stand-in answers.
fn boj_check() -> (String, String, qrp_data::Date) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let today = qrp_data::Date(((secs + 9 * 3600) / 86_400) as i32);
    let month = |day: qrp_data::Date| day.to_string()[..7].replace('-', "");
    (
        month(qrp_data::Date(today.0 - 40)),
        month(today),
        qrp_data::Date(today.0 - 3),
    )
}

fn boj_mock() -> Mock {
    let series = |dates: Value, values: Value| {
        json!({"STATUS": 200, "NEXTPOSITION": null, "RESULTSET": [{"SERIES_CODE": "FXERD04",
               "VALUES": {"SURVEY_DATES": dates, "VALUES": values}}]})
    };
    let (start, end, latest) = boj_check();
    let latest: u64 = latest.to_string().replace('-', "").parse().unwrap();
    let routes = [
        (
            format!(
                "getDataCode?format=json&lang=jp&db=FM08&startDate={start}&endDate={end}&code=FXERD04"
            ),
            series(json!([latest]), json!([144.0])),
        ),
        (
            "getDataCode?format=json&lang=jp&db=FM08&startDate=202311&endDate=202401&code=FXERD04"
                .to_owned(),
            series(
                json!([20231229, 20240102, 20240104, 20240105]),
                json!([140.0, 141.5, null, 144.0]),
            ),
        ),
    ];
    Mock::start(
        routes
            .into_iter()
            .map(|(key, body)| (key, (200, body.to_string())))
            .collect(),
    )
}

const JQUANTS_KEY: &str = "secret-jquants-key";

struct Env {
    dir: TempDir,
    port: u16,
    jquants: Mock,
    boj: Mock,
}

impl Env {
    /// Installs a dist with a stand-in built screen and starts the Service against the mocks.
    fn start() -> Env {
        // The port is chosen free and closed before the Service takes it: a test run beside this one may
        // take it in between (seen on Windows, the Service ends with exit code 1, 旧Issue 2005), so it is tried
        // again on another port.
        let mut failed = Vec::new();
        for _ in 0..5 {
            match Env::try_start() {
                Ok(env) => return env,
                Err(text) => failed.push(text),
            }
        }
        panic!(
            "the Service did not start in 5 tries:\n{}",
            failed.join("\n---\n")
        );
    }

    fn try_start() -> Result<Env, String> {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let env = Env {
            dir: consent::agreed_home(),
            port,
            jquants: jquants_mock(),
            boj: boj_mock(),
        };
        let dist = env.dir.path().join("dist");
        fs::create_dir_all(dist.join("web/assets")).unwrap();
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
        fs::write(dist.join("web/assets/app.js"), "console.log(1)").unwrap();
        env.qrp(&["install", dist.to_str().unwrap()]);
        match env.try_qrp(&["start"]) {
            Ok(_) => Ok(env),
            Err(text) => {
                // What the Service said before it ended.
                let log =
                    fs::read_to_string(env.home().join("logs/service.log")).unwrap_or_default();
                let from = log.len().saturating_sub(2000);
                let from = (from..log.len())
                    .find(|&i| log.is_char_boundary(i))
                    .unwrap_or(log.len());
                Err(format!(
                    "{text}\nservice.log (the last 2000 bytes):\n{}",
                    &log[from..]
                ))
            }
        }
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn qrp(&self, args: &[&str]) -> String {
        self.try_qrp(args).unwrap_or_else(|text| panic!("{text}"))
    }

    fn try_qrp(&self, args: &[&str]) -> Result<String, String> {
        let output = Command::new(env!("CARGO_BIN_EXE_quantsdig"))
            .args(args)
            .env("QRP_HOME", self.home())
            .env("QRP_PORT", self.port.to_string())
            .env("QRP_TEST_JQUANTS_BASE", &self.jquants.base)
            .env("QRP_TEST_BOJ_BASE", &self.boj.base)
            .env("QRP_TEST_JPX_BASE", &self.boj.base)
            .env("QRP_TEST_LOOPBACK_ONLY", "1")
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        if output.status.success() {
            Ok(text)
        } else {
            Err(format!("qrp {args:?}: {text}"))
        }
    }

    /// One request with the given extra headers; the status, `Content-Type` and body.
    fn raw(&self, method: &str, path: &str, headers: &str, body: &str) -> (u16, String, String) {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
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

    /// A request as the screen sends it; the status and the JSON body.
    fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let host = format!("Host: 127.0.0.1:{}\r\n", self.port);
        let (headers, body) = match body {
            Some(body) => (
                format!("{host}Content-Type: application/json\r\n"),
                body.to_string(),
            ),
            None => (host, String::new()),
        };
        let (status, _, text) = self.raw(method, path, &headers, &body);
        (status, serde_json::from_str(&text).unwrap())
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

    fn snapshot(&self) -> Value {
        self.ok("GET", "/api/setup", None)
    }

    /// Waits until task `id` has ended and returns it.
    fn ended(&self, id: &Value) -> Value {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let snapshot = self.snapshot();
            let task = snapshot["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| &t["id"] == id)
                .cloned()
                .unwrap();
            if task["state"] == "COMPLETED" || task["state"] == "FAILED" {
                return task;
            }
            assert!(Instant::now() < deadline, "task {id} did not end: {task}");
            thread::sleep(Duration::from_millis(100));
        }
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

#[test]
fn jquants_credentials_check_plan_confirm_progress_and_daily() {
    let env = Env::start();
    let snapshot = env.snapshot();
    assert_eq!(snapshot["jquants"]["credential"], "MISSING");
    assert_eq!(snapshot["jquants"]["rate_limit_per_minute"], 5);
    assert_eq!(snapshot["jquants"]["coverage"], Value::Null);
    assert_eq!(snapshot["jquants"]["daily"]["enabled"], false);
    assert_eq!(snapshot["settings"], Value::Null);
    assert_eq!(snapshot["tasks"], json!([]));
    // The built-in sources are listed before anything is fetched, and no kind of real data is
    // here yet.
    let ids: Vec<&str> = snapshot["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|source| source["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["jquants", "jpx", "boj", "ecb", "cftc", "bis"]);
    let jquants = &snapshot["sources"][0];
    assert_eq!(
        (&jquants["kind"], &jquants["needs_key"], &jquants["holds"]),
        (&json!("DATA"), &json!(true), &json!(false))
    );
    assert_eq!(
        snapshot["data_kinds"],
        json!({"jp_equity": false, "fx": false})
    );

    // The key is saved private and never comes back.
    env.refused(
        "PUT",
        "/api/setup/credentials/jquants",
        json!({"api_key": "has space"}),
        400,
        "INVALID_API_KEY",
    );
    let saved = env.ok(
        "PUT",
        "/api/setup/credentials/jquants",
        Some(json!({"api_key": JQUANTS_KEY})),
    );
    assert_eq!(saved, json!({"credential": "CONFIGURED"}));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let key_file = env.home().join("data/credentials/jquants");
        assert_eq!(
            fs::metadata(&key_file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // On the disk the key is wrapped with the machine's key, kept under the home and outside
    // the data root (docs/spec/data.md §4.15); the Service still reads it (the checks below).
    let kept = fs::read(env.home().join("data/credentials/jquants")).unwrap();
    assert!(kept.starts_with(b"QDSECRT1"));
    assert!(
        !kept
            .windows(JQUANTS_KEY.len())
            .any(|w| w == JQUANTS_KEY.as_bytes())
    );
    assert!(env.home().join("keys/secrets").exists());
    env.refused(
        "PUT",
        "/api/setup/jquants/rate-limit",
        json!({"per_minute": 0}),
        400,
        "INVALID_RATE_LIMIT",
    );
    // 60000 requests per minute: 1ms apart, so the test does not wait.
    env.ok(
        "PUT",
        "/api/setup/jquants/rate-limit",
        Some(json!({"per_minute": 60000})),
    );

    // A plan needs a successful connection check, within the subscription's days.
    let plan =
        json!({"source": "jquants", "from": "2024-01-04", "to": "2024-01-05", "daily": true});
    env.refused(
        "POST",
        "/api/setup/plans",
        plan.clone(),
        409,
        "JQUANTS_NOT_CHECKED",
    );
    let check = env.ok("POST", "/api/setup/jquants/check", Some(json!({})));
    assert_eq!(
        (&check["ok"], &check["start"], &check["end"]),
        (&json!(true), &json!("2024-01-01"), &json!("2024-01-05"))
    );
    env.refused(
        "POST",
        "/api/setup/plans",
        json!({"source": "jquants", "from": "2024-01-04", "to": "2024-01-06"}),
        400,
        "PLAN_OUT_OF_RANGE",
    );
    let planned = env.ok("POST", "/api/setup/plans", Some(plan));
    // 2024-01-04 and 01-05 are a Thursday and a Friday: the calendar, TOPIX and 5 requests
    // a day (the bars, the master, the valuation, `fins/summary`, `fins/earnings-date`).
    assert_eq!(
        planned["estimate"],
        json!({"requests": 12, "per_minute": 60000, "minutes": 1})
    );
    assert_eq!(
        (
            &planned["target"],
            &planned["daily"],
            &planned["from"],
            &planned["to"]
        ),
        (
            &json!("ALL_INSTRUMENTS"),
            &json!(true),
            &json!("2024-01-04"),
            &json!("2024-01-05")
        )
    );
    // Nothing is queued before the Human confirmation.
    assert_eq!(env.snapshot()["tasks"], json!([]));
    let confirm = format!(
        "/api/setup/plans/{}/confirm",
        planned["plan_id"].as_str().unwrap()
    );
    env.refused(
        "POST",
        &confirm,
        json!({}),
        400,
        "HUMAN_CONFIRMATION_REQUIRED",
    );
    let queued = env.ok("POST", &confirm, Some(json!({"human_confirmed": true})));
    assert_eq!(queued["task"]["state"], "QUEUED");
    assert_eq!(queued["task"]["origin"], "CONFIRM");
    env.refused(
        "POST",
        &confirm,
        json!({"human_confirmed": true}),
        404,
        "PLAN_NOT_FOUND",
    );

    let task = env.ended(&queued["task"]["id"]);
    assert_eq!(task["state"], "COMPLETED", "{task}");
    assert_eq!(task["progress"], json!({"done": 2, "total": 2}));
    let snapshot = env.snapshot();
    let coverage = &snapshot["jquants"]["coverage"];
    assert_eq!(
        (
            &coverage["first"],
            &coverage["last"],
            &coverage["instruments"]
        ),
        (&json!("2024-01-04"), &json!("2024-01-05"), &json!(2))
    );
    assert_eq!(coverage["fetched_at"], task["finished_at"]);
    assert_eq!(
        snapshot["data_kinds"],
        json!({"jp_equity": true, "fx": false})
    );
    let jquants = &snapshot["sources"][0];
    assert_eq!(jquants["holds"], true);
    let bars = jquants["relations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|relation| relation["relation"] == "daily_market")
        .unwrap();
    assert_eq!(
        (&bars["first"], &bars["last"]),
        (&json!("2024-01-04"), &json!("2024-01-05"))
    );
    assert_eq!(snapshot["sources"][3]["holds"], false);
    assert_eq!(snapshot["jquants"]["daily"]["enabled"], true);
    assert_eq!(snapshot["jquants"]["daily"]["start"], "2024-01-04");
    // The key went to J-Quants in the header only and never into an answer.
    assert!(
        env.jquants
            .requests()
            .iter()
            .all(|r| r.contains(JQUANTS_KEY))
    );
    assert!(!snapshot.to_string().contains(JQUANTS_KEY));

    // A finished task is neither cancelled nor resumed; unknown ones are not found.
    let id = task["id"].as_u64().unwrap();
    env.refused(
        "POST",
        &format!("/api/setup/tasks/{id}/cancel"),
        json!({}),
        409,
        "TASK_NOT_CANCELLABLE",
    );
    env.refused(
        "POST",
        &format!("/api/setup/tasks/{id}/resume"),
        json!({}),
        409,
        "TASK_NOT_RESUMABLE",
    );
    env.refused(
        "POST",
        "/api/setup/tasks/99/cancel",
        json!({}),
        404,
        "TASK_NOT_FOUND",
    );

    // The daily fetch is enabled only by a Confirm, and can be disabled on its own.
    env.refused(
        "PUT",
        "/api/setup/jquants/daily",
        json!({"enabled": true}),
        409,
        "DAILY_REQUIRES_CONFIRM",
    );
    let daily = env.ok(
        "PUT",
        "/api/setup/jquants/daily",
        Some(json!({"enabled": false})),
    );
    assert_eq!(daily["daily"]["enabled"], false);
    assert_eq!(env.snapshot()["jquants"]["daily"]["enabled"], false);
    // The hour of the day's run is a setting (0 to 23) and does not turn anything on or off.
    assert_eq!(env.snapshot()["jquants"]["daily_hour_jst"], 19);
    for bad in [json!({"hour_jst": 24}), json!({"hour_jst": "7"}), json!({})] {
        env.refused("PUT", "/api/setup/jquants/daily", bad, 400, "INVALID_DAILY");
    }
    let daily = env.ok(
        "PUT",
        "/api/setup/jquants/daily",
        Some(json!({"hour_jst": 23})),
    );
    assert_eq!(daily["daily"]["hour_jst"], 23);
    assert_eq!(env.snapshot()["jquants"]["daily_hour_jst"], 23);
    // The hour from which the compute of the day after is due is a setting too.
    assert_eq!(env.snapshot()["jquants"]["daily_compute_hour_jst"], 1);
    for bad in [
        json!({"compute_hour_jst": 24}),
        json!({"compute_hour_jst": "7"}),
    ] {
        env.refused("PUT", "/api/setup/jquants/daily", bad, 400, "INVALID_DAILY");
    }
    let daily = env.ok(
        "PUT",
        "/api/setup/jquants/daily",
        Some(json!({"compute_hour_jst": 5})),
    );
    assert_eq!(daily["daily"]["compute_hour_jst"], 5);
    assert_eq!(daily["daily"]["hour_jst"], 23);
    assert_eq!(env.snapshot()["jquants"]["daily_compute_hour_jst"], 5);

    // A new key forgets the check.
    env.ok(
        "PUT",
        "/api/setup/credentials/jquants",
        Some(json!({"api_key": "another-key"})),
    );
    assert_eq!(env.snapshot()["jquants"]["connection"], Value::Null);
}

#[test]
fn boj_settings_resume_and_cancel() {
    let env = Env::start();
    // The 日本銀行 API takes no key.
    env.refused(
        "PUT",
        "/api/setup/credentials/boj",
        json!({"api_key": "any"}),
        404,
        "NOT_FOUND",
    );
    let check = env.ok("POST", "/api/setup/boj/check", Some(json!({})));
    assert_eq!(
        (&check["ok"], &check["latest"]),
        (&json!(true), &json!(boj_check().2.to_string()))
    );
    env.refused(
        "POST",
        "/api/setup/plans",
        json!({"source": "boj", "from": "2024-01-02", "to": "2024-01-05", "daily": true}),
        400,
        "DAILY_NOT_SUPPORTED",
    );
    let plan = env.ok(
        "POST",
        "/api/setup/plans",
        Some(json!({"source": "boj", "from": "2024-01-02", "to": "2024-01-05"})),
    );
    assert_eq!(plan["target"], "USDJPY");
    assert_eq!(plan["estimate"], Value::Null);
    let confirm = format!(
        "/api/setup/plans/{}/confirm",
        plan["plan_id"].as_str().unwrap()
    );
    let queued = env.ok("POST", &confirm, Some(json!({"human_confirmed": true})));
    let task = env.ended(&queued["task"]["id"]);
    assert_eq!(task["state"], "COMPLETED", "{task}");
    let coverage = &env.snapshot()["boj"]["coverage"];
    assert_eq!(
        (&coverage["first"], &coverage["last"]),
        (&json!("2024-01-02"), &json!("2024-01-05"))
    );

    // A failed fetch (the stand-in answers 404 for this period) is resumed once.
    let plan = env.ok(
        "POST",
        "/api/setup/plans",
        Some(json!({"source": "boj", "from": "2023-01-02", "to": "2023-01-05"})),
    );
    let confirm = format!(
        "/api/setup/plans/{}/confirm",
        plan["plan_id"].as_str().unwrap()
    );
    let queued = env.ok("POST", &confirm, Some(json!({"human_confirmed": true})));
    let failed = env.ended(&queued["task"]["id"]);
    assert_eq!(
        (&failed["state"], &failed["reason"]),
        (&json!("FAILED"), &json!("BOJ_HTTP_404"))
    );
    let id = failed["id"].as_u64().unwrap();
    let resumed = env.ok(
        "POST",
        &format!("/api/setup/tasks/{id}/resume"),
        Some(json!({})),
    );
    assert_eq!(resumed["task"]["origin"], "RESUME");
    assert_eq!(
        (&resumed["task"]["from"], &resumed["task"]["to"]),
        (&json!("2023-01-02"), &json!("2023-01-05"))
    );
    env.refused(
        "POST",
        &format!("/api/setup/tasks/{id}/resume"),
        json!({}),
        409,
        "TASK_NOT_RESUMABLE",
    );
    // The resumed task is cancelled, or has failed already; either way it ends FAILED.
    let resumed_id = resumed["task"]["id"].as_u64().unwrap();
    let (status, _) = env.call(
        "POST",
        &format!("/api/setup/tasks/{resumed_id}/cancel"),
        Some(json!({})),
    );
    assert!(status == 200 || status == 409, "{status}");
    let ended = env.ended(&resumed["task"]["id"]);
    assert_eq!(ended["state"], "FAILED");

    // Settings.
    env.refused(
        "PUT",
        "/api/setup/settings",
        json!({"target_gross_budget_jpy": 0, "minimum_purchasable_lots": 1}),
        400,
        "INVALID_SETTINGS",
    );
    let settings = json!({"target_gross_budget_jpy": 3000000, "minimum_purchasable_lots": 2});
    let saved = env.ok("PUT", "/api/setup/settings", Some(settings.clone()));
    // The tax option is on when not given (docs/spec/costs.md); the budget option is off.
    let expected = json!({"target_gross_budget_jpy": 3000000, "minimum_purchasable_lots": 2, "withholding_tax": true, "budget_follows_cash": false});
    assert_eq!(saved["settings"], expected);
    assert_eq!(env.snapshot()["settings"], expected);
    let off = json!({"target_gross_budget_jpy": 3000000, "minimum_purchasable_lots": 2, "withholding_tax": false, "budget_follows_cash": false});
    let saved = env.ok("PUT", "/api/setup/settings", Some(off.clone()));
    assert_eq!(saved["settings"], off);
    let follows = json!({"target_gross_budget_jpy": 3000000, "minimum_purchasable_lots": 2, "withholding_tax": true, "budget_follows_cash": true});
    let saved = env.ok("PUT", "/api/setup/settings", Some(follows.clone()));
    assert_eq!(saved["settings"], follows);
    env.refused(
        "PUT",
        "/api/setup/settings",
        json!({"target_gross_budget_jpy": 3000000, "minimum_purchasable_lots": 2, "withholding_tax": "yes"}),
        400,
        "INVALID_SETTINGS",
    );
}

#[test]
fn serves_the_screen_and_refuses_other_sites() {
    let env = Env::start();
    let host = format!("Host: 127.0.0.1:{}\r\n", env.port);
    for path in ["/", "/setup"] {
        let (status, content_type, body) = env.raw("GET", path, &host, "");
        assert_eq!(status, 200, "{path}");
        assert_eq!(content_type, "text/html; charset=utf-8");
        assert!(body.contains("<title>QuantsDig</title>"));
    }
    let (status, content_type, _) = env.raw("GET", "/assets/app.js", &host, "");
    assert_eq!(
        (status, content_type.as_str()),
        (200, "text/javascript; charset=utf-8")
    );
    assert_eq!(env.raw("GET", "/assets/missing.js", &host, "").0, 404);
    assert_eq!(env.raw("GET", "/../BUILD_ID", &host, "").0, 400);
    assert_eq!(env.raw("GET", "/api/nothing", &host, "").0, 404);

    // Another site cannot drive the API: a foreign Host (DNS rebinding), a foreign Origin,
    // or a body that is not JSON (a form post without a preflight).
    assert_eq!(
        env.raw("GET", "/api/setup", "Host: evil.example:8101\r\n", "")
            .0,
        403
    );
    let origin = format!("{host}Origin: http://evil.example\r\nContent-Type: application/json\r\n");
    assert_eq!(env.raw("PUT", "/api/setup/settings", &origin, "{}").0, 403);
    let form = format!("{host}Content-Type: text/plain\r\n");
    assert_eq!(env.raw("PUT", "/api/setup/settings", &form, "{}").0, 415);
    let local = format!("{host}Origin: http://localhost:5173\r\n");
    assert_eq!(env.raw("GET", "/api/setup", &local, "").0, 200);
    // Another site cannot frame the screen to lead the user's clicks.
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, env.port)).unwrap();
    write!(
        stream,
        "GET /setup HTTP/1.1\r\n{host}Connection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let head = response.split_once("\r\n\r\n").unwrap().0;
    assert!(head.contains("\r\nX-Frame-Options: DENY\r\n"), "{head}");
    assert!(
        head.contains("\r\nContent-Security-Policy: default-src 'self'; script-src 'self' 'sha256-")
            && head.contains("; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'\r\n"),
        "{head}"
    );
    // An AI client on this machine speaks MCP to the same port: a tool asks this Service
    // and answers; a page of another site and another name do not get in.
    let json = format!("{host}Content-Type: application/json\r\n");
    let (status, _, text) = env.raw(
        "POST",
        "/mcp",
        &json,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"strategy_list","arguments":{}}}"#,
    );
    assert_eq!(status, 200, "{text}");
    let answer: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(answer["result"]["isError"], false, "{text}");
    let (_, _, text) = env.raw(
        "POST",
        "/mcp",
        &json,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    );
    assert!(text.contains("\"name\":\"qql_run\""), "{text}");
    assert!(text.contains("\"name\":\"strategy_save\""), "{text}");
    assert_eq!(env.raw("POST", "/mcp", &origin, "{}").0, 403);
    assert_eq!(
        env.raw(
            "POST",
            "/mcp",
            "Host: evil.example:8101\r\nContent-Type: application/json\r\n",
            "{}"
        )
        .0,
        403
    );
    // The health check is unchanged.
    assert!(env.qrp(&["doctor"]).contains("ok   build: a"));
}

#[test]
fn answers_the_public_origin_behind_a_reverse_proxy() {
    let env = Env::start();
    let file = env.home().join("public-origin");
    // A file that is not one origin keeps the Service from starting.
    fs::write(&file, "https://Mac.example.ts.net/\n").unwrap();
    env.qrp(&["stop"]);
    let refused = Command::new(env!("CARGO_BIN_EXE_quantsdig"))
        .arg("start")
        .env("QRP_HOME", env.home())
        .env("QRP_PORT", env.port.to_string())
        .output()
        .unwrap();
    assert!(!refused.status.success());
    let log = fs::read_to_string(env.home().join("logs/service.log")).unwrap();
    assert!(log.contains("public-origin must be one origin"), "{log}");

    fs::write(&file, "https://mac.example.ts.net\n").unwrap();
    env.qrp(&["start"]);
    assert!(
        env.qrp(&["status"])
            .contains("public: https://mac.example.ts.net (read at start)")
    );
    let public = "Host: mac.example.ts.net\r\n";
    assert_eq!(env.raw("GET", "/setup", public, "").0, 200);
    assert_eq!(env.raw("GET", "/api/setup", public, "").0, 200);
    let settings = r#"{"target_gross_budget_jpy": 3000000, "minimum_purchasable_lots": 2}"#;
    let same =
        format!("{public}Origin: https://mac.example.ts.net\r\nContent-Type: application/json\r\n");
    assert_eq!(
        env.raw("PUT", "/api/setup/settings", &same, settings).0,
        200
    );
    // Only that origin: not over http, not another host of the same domain.
    for (host, origin) in [
        ("mac.example.ts.net", "http://mac.example.ts.net"),
        ("mac.example.ts.net", "https://other.example.ts.net"),
    ] {
        let headers =
            format!("Host: {host}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\n");
        assert_eq!(
            env.raw("PUT", "/api/setup/settings", &headers, settings).0,
            403,
            "{origin}"
        );
    }
    for host in ["other.example.ts.net", "mac.example.ts.net:8443"] {
        let headers = format!("Host: {host}\r\n");
        assert_eq!(env.raw("GET", "/api/setup", &headers, "").0, 403, "{host}");
    }
    // Loopback keeps working.
    let local = format!("Host: 127.0.0.1:{}\r\n", env.port);
    assert_eq!(env.raw("GET", "/api/setup", &local, "").0, 200);
}

#[test]
fn lan_access_opens_the_screen_to_private_networks_only() {
    let env = Env::start();
    let file = env.home().join("lan-access");
    let start = || {
        Command::new(env!("CARGO_BIN_EXE_quantsdig"))
            .arg("start")
            .env("QRP_HOME", env.home())
            .env("QRP_PORT", env.port.to_string())
            // Listening on every interface from a copy of the binary in a throw-away folder is
            // asked about by the firewall of Windows each time: the test is reached from here only.
            .env("QRP_TEST_LOOPBACK_ONLY", "1")
            .output()
            .unwrap()
    };
    // A file that is not a list of private networks keeps the Service from starting.
    env.qrp(&["stop"]);
    for bad in ["", "0.0.0.0/0\n", "192.168.1.5/24\n", "8.8.8.0/24\n"] {
        fs::write(&file, bad).unwrap();
        assert!(!start().status.success(), "{bad:?}");
        let log = fs::read_to_string(env.home().join("logs/service.log")).unwrap();
        assert!(log.contains("lan-access"), "{bad:?}: {log}");
    }

    fs::write(&file, "# home\n192.168.1.0/24\n10.0.0.0/8\n").unwrap();
    assert!(start().status.success());
    let status = env.qrp(&["status"]);
    assert!(
        status.contains(
            "lan: 192.168.1.0/24, 10.0.0.0/8 (read at start; view, try, save and delete)"
        ),
        "{status}"
    );
    let log = fs::read_to_string(env.home().join("logs/service.log")).unwrap();
    assert!(log.contains("LAN: 192.168.1.0/24, 10.0.0.0/8"), "{log}");
    // Kept on loopback by the test's variable (what a LAN Service listens on is decided in service.rs).
    assert!(
        log.contains("QRP_TEST_LOOPBACK_ONLY: listening on loopback only"),
        "{log}"
    );
    // This machine keeps its full access.
    assert_eq!(env.call("GET", "/api/setup", None).0, 200);
    assert_eq!(env.call("GET", "/api/accounts", None).0, 200);

    // Removing the file puts the Service back on 127.0.0.1 only.
    fs::remove_file(&file).unwrap();
    env.qrp(&["stop"]);
    env.qrp(&["start"]);
    assert!(!env.qrp(&["status"]).contains("lan:"));
}

/// The input schema of the tool `name` in a `tools/list` answer.
fn answer_schema(text: &str, name: &str) -> Value {
    let answer: Value = serde_json::from_str(text).unwrap();
    answer["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == name)
        .unwrap()["inputSchema"]
        .clone()
}

#[test]
fn the_remote_entry_is_a_second_port_that_serves_only_what_it_lists() {
    let env = Env::start();
    let file = env.home().join("remote-entry");
    let start = || {
        Command::new(env!("CARGO_BIN_EXE_quantsdig"))
            .arg("start")
            .env("QRP_HOME", env.home())
            .env("QRP_PORT", env.port.to_string())
            .output()
            .unwrap()
    };
    // Without the file there is no second listener.
    let remote_port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, remote_port)).is_err());

    // A file that is not one port and one origin keeps the Service from starting.
    env.qrp(&["stop"]);
    for bad in [
        "".to_owned(),
        format!("{remote_port}\n"),
        format!("{} https://mac.example.ts.net:8443\n", env.port),
        format!("{remote_port} http://mac.example.ts.net:8443\n"),
    ] {
        fs::write(&file, &bad).unwrap();
        assert!(!start().status.success(), "{bad:?}");
        let log = fs::read_to_string(env.home().join("logs/service.log")).unwrap();
        assert!(log.contains("remote-entry must be"), "{bad:?}: {log}");
    }

    fs::write(
        &file,
        format!("{remote_port} https://mac.example.ts.net:8443\n"),
    )
    .unwrap();
    assert!(start().status.success());
    let status = env.qrp(&["status"]);
    assert!(
        status.contains(&format!(
            "remote: 127.0.0.1:{remote_port} for https://mac.example.ts.net:8443 (read at start"
        )),
        "{status}"
    );
    let remote_full = |method: &str, path: &str, headers: &str, body: &str| -> (u16, String) {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, remote_port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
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
    };
    let remote = |method: &str, path: &str, headers: &str, body: &str| -> u16 {
        remote_full(method, path, headers, body).0
    };
    let host = "Host: mac.example.ts.net:8443\r\n";
    let json = format!("{host}Content-Type: application/json\r\n");

    // What it lists is served (the Strategy list is a read; QQL with no body is refused as a
    // request, not as a route).
    assert_eq!(remote("GET", "/api/health", host, ""), 200);
    assert_eq!(remote("GET", "/api/rules", host, ""), 200);
    assert_eq!(remote("GET", "/api/strategies", host, ""), 200);
    assert_eq!(remote("POST", "/api/qql/run", &json, "{}"), 400);

    // Everything else is refused, by name, whatever the screen's port would answer.
    for (method, path) in [
        ("GET", "/api/setup"),
        ("GET", "/api/accounts"),
        ("GET", "/api/mcp"),
        ("PUT", "/api/setup/credentials/jquants"),
        ("PUT", "/api/setup/settings"),
        ("POST", "/api/setup/plans"),
        ("POST", "/api/strategies/s1/hide"),
        ("POST", "/api/operations"),
        ("POST", "/api/agent/conversations"),
        ("GET", "/api/health/extra"),
        ("DELETE", "/api/strategies"),
    ] {
        assert_eq!(remote(method, path, &json, "{}"), 403, "{method} {path}");
    }
    // Deleting a Strategy is listed: an empty body is refused as a request, not as a route.
    assert_eq!(
        remote("POST", "/api/strategies/s1/delete", &json, "{}"),
        400
    );
    // MCP over HTTP: the Strategy tools (no operations), each call one POST and one answer.
    let rpc = |body: &str| remote_full("POST", "/mcp", &json, body);
    let (status, text) = rpc(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
    );
    assert_eq!(status, 200);
    let answer: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(answer["result"]["serverInfo"]["name"], "quantsdig");
    let (status, text) = rpc(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    assert_eq!(status, 200);
    let answer: Value = serde_json::from_str(&text).unwrap();
    let names: Vec<&str> = answer["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"qql_run") && names.contains(&"strategy_list"),
        "{names:?}"
    );
    for operation in [
        "install", "update", "rollback", "start", "stop", "status", "doctor",
    ] {
        assert!(!names.contains(&operation), "{operation}");
    }
    let (status, text) = rpc(
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"qql_run","arguments":{}}}"#,
    );
    assert_eq!(status, 200);
    let answer: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(answer["result"]["isError"], true, "{text}");
    assert!(text.contains("qql_run needs"), "{text}");
    for writer in [
        "strategy_save",
        "strategy_delete",
        "feature_save",
        "part_save",
        "qql_cancel",
    ] {
        assert!(names.contains(&writer), "{writer}");
    }
    // The sweep's routes are not on the remote door's list (HTTP: 403), so neither the list nor a call of
    // `/mcp` has the tool.
    assert!(!names.contains(&"qql_sweep"), "{names:?}");
    let (status, text) = rpc(
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"qql_sweep","arguments":{"action":"status"}}}"#,
    );
    assert_eq!(status, 200);
    assert!(text.contains("qql_sweep is not served over HTTP"), "{text}");
    // A tool's call asks the Service as the tools of stdio do.
    let call = |name: &str, arguments: Value| -> Value {
        let body = serde_json::json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}});
        let (status, text) = rpc(&body.to_string());
        assert_eq!(status, 200, "{name}: {text}");
        serde_json::from_str(&text).unwrap()
    };
    let listed = call("strategy_list", serde_json::json!({}));
    assert_eq!(listed["result"]["isError"], false, "{listed}");
    // The result is sent once, as the text: no `structuredContent` beside it on this entry.
    assert!(
        listed["result"].get("structuredContent").is_none(),
        "{listed}"
    );
    let said: Value =
        serde_json::from_str(listed["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(said["strategies"], serde_json::json!([]));
    let gone = call(
        "strategy_delete",
        serde_json::json!({"strategy_id": "s404"}),
    );
    assert_eq!(gone["result"]["isError"], true, "{gone}");
    assert!(gone.to_string().contains("STRATEGY_NOT_FOUND"), "{gone}");
    // The operations stay on the machine itself, and `evidence` (a file written where the
    // caller says) is taken only by the server the caller started.
    let operation = call("status", serde_json::json!({}));
    assert_eq!(operation["error"]["code"], -32602, "{operation}");
    assert!(
        operation.to_string().contains("not served over HTTP"),
        "{operation}"
    );
    let evidence = call(
        "qql_run",
        serde_json::json!({"query": {"kind": "fx_bars"}, "evidence": "/tmp/x"}),
    );
    assert_eq!(evidence["result"]["isError"], true, "{evidence}");
    assert!(
        evidence.to_string().contains("unexpected: evidence"),
        "{evidence}"
    );
    let schema = answer_schema(
        &rpc(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).1,
        "qql_run",
    );
    assert!(schema["properties"].get("evidence").is_none(), "{schema}");
    let (status, text) = rpc(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    assert_eq!((status, text.as_str()), (202, ""));
    let (status, text) = rpc("not json");
    assert_eq!(status, 200);
    assert!(text.contains("-32700"), "{text}");
    assert_eq!(remote("GET", "/mcp", host, ""), 405);
    assert_eq!(remote("POST", "/mcp", host, "{}"), 415);
    assert_eq!(
        remote(
            "POST",
            "/mcp",
            "Host: 127.0.0.1\r\nContent-Type: application/json\r\n",
            "{}"
        ),
        403
    );
    // The screen's port has a /mcp of its own, for what came through this machine
    // (`serves_the_screen_and_refuses_other_sites`).
    let (status, _, text) = env.raw(
        "POST",
        "/mcp",
        &format!(
            "Host: 127.0.0.1:{}\r\nContent-Type: application/json\r\n",
            env.port
        ),
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    );
    assert_eq!(status, 200);
    assert!(text.contains("\"name\":\"strategy_list\""), "{text}");

    // The screen is not served on this port.
    assert_eq!(remote("GET", "/", host, ""), 404);
    assert_eq!(remote("GET", "/setup", host, ""), 404);

    // The origin's host only: not loopback (DNS rebinding), not another host, not another Origin.
    for headers in [
        format!("Host: 127.0.0.1:{remote_port}\r\n"),
        "Host: mac.example.ts.net\r\n".to_owned(),
        "Host: other.example.ts.net:8443\r\n".to_owned(),
        String::new(),
        format!("{host}Origin: http://mac.example.ts.net:8443\r\n"),
        format!("{host}Origin: https://other.example.ts.net:8443\r\n"),
    ] {
        assert_eq!(
            remote("GET", "/api/health", &headers, ""),
            403,
            "{headers:?}"
        );
    }
    assert_eq!(
        remote(
            "GET",
            "/api/health",
            &format!("{host}Origin: https://mac.example.ts.net:8443\r\n"),
            ""
        ),
        200
    );

    // The screen's port is unchanged: still the full API on loopback, and the remote origin is
    // not accepted there.
    assert_eq!(env.call("GET", "/api/setup", None).0, 200);
    assert_eq!(env.raw("GET", "/api/setup", host, "").0, 403);

    // The log holds time, method, path, status and milliseconds, and nothing else.
    let log = fs::read_to_string(env.home().join("logs/remote.log")).unwrap();
    assert!(log.contains(" GET /api/health 200 "), "{log}");
    assert!(log.contains(" GET /api/setup 403 "), "{log}");
    assert!(!log.contains("mac.example.ts.net"), "{log}");
    assert!(log.lines().all(|l| l.split(' ').count() == 5), "{log}");

    // An entry whose line ends with `read-only` neither saves nor deletes: the tools that
    // change something are not listed and not run, and the API's own calls are refused.
    fs::write(
        &file,
        format!("{remote_port} https://mac.example.ts.net:8443 read-only\n"),
    )
    .unwrap();
    env.qrp(&["stop"]);
    assert!(start().status.success());
    let rpc = |body: &str| remote_full("POST", "/mcp", &json, body);
    let (_, text) = rpc(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    for writer in [
        "strategy_save",
        "strategy_delete",
        "feature_save",
        "part_save",
        "qql_cancel",
        "qql_sweep",
    ] {
        assert!(
            !text.contains(&format!("\"name\":\"{writer}\"")),
            "{writer}"
        );
    }
    assert!(text.contains("\"name\":\"strategy_list\""), "{text}");
    let (status, text) = rpc(
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"strategy_delete","arguments":{"strategy_id":"s1"}}}"#,
    );
    assert_eq!(status, 200);
    assert!(text.contains("this entry is read-only"), "{text}");
    let (status, text) = rpc(
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"strategy_list","arguments":{}}}"#,
    );
    assert_eq!(status, 200);
    assert!(text.contains("\"isError\":false"), "{text}");
    for path in ["/api/strategies", "/api/strategies/s1/delete"] {
        let (status, text) = remote_full("POST", path, &json, "{}");
        assert_eq!(status, 403, "{path}");
        assert!(text.contains("REMOTE_READ_ONLY"), "{path}: {text}");
    }
    assert_eq!(remote("GET", "/api/strategies", host, ""), 200);

    // Removing the file puts the Service back on the screen's port only.
    fs::remove_file(&file).unwrap();
    env.qrp(&["stop"]);
    env.qrp(&["start"]);
    assert!(!env.qrp(&["status"]).contains("remote:"));
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, remote_port)).is_err());
}

/// Writes `remote-token` as a person is told to: readable by its owner only.
fn put_remote_token(path: &std::path::Path, text: &str, mode: u32) {
    fs::write(path, text).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
    #[cfg(not(unix))]
    let _ = mode;
}

#[test]
fn the_remote_token_is_asked_on_every_call_of_the_remote_entry() {
    let env = Env::start();
    let entry = env.home().join("remote-entry");
    let token_file = env.home().join("remote-token");
    let token = "t0ken-0123456789abcdef0123456789abcdef";
    let start = || {
        Command::new(env!("CARGO_BIN_EXE_quantsdig"))
            .arg("start")
            .env("QRP_HOME", env.home())
            .env("QRP_PORT", env.port.to_string())
            .output()
            .unwrap()
    };
    let service_log = || fs::read_to_string(env.home().join("logs/service.log")).unwrap();
    let remote_port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let remote = |method: &str, path: &str, headers: &str, body: &str| -> (u16, String) {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, remote_port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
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
    };
    env.qrp(&["stop"]);

    // A token that is not a long line keeps the Service from starting, and the log does not
    // repeat it.
    fs::write(
        &entry,
        format!("{remote_port} https://mac.example.ts.net:8443\n"),
    )
    .unwrap();
    for bad in ["guess-me-1", "two words 0123456789abcdef0123456789abcdef"] {
        put_remote_token(&token_file, bad, 0o600);
        assert!(!start().status.success(), "{bad:?}");
        let log = service_log();
        assert!(log.contains("remote-token must be"), "{log}");
        assert!(!log.contains(bad), "{log}");
    }
    // Nor one that other users of the machine can read.
    #[cfg(unix)]
    {
        put_remote_token(&token_file, token, 0o644);
        assert!(!start().status.success());
        assert!(service_log().contains("chmod 600"), "{}", service_log());
    }

    // With the token, every call of the entry carries it: the listed calls, the unlisted ones
    // and MCP alike answer 401 without it.
    put_remote_token(&token_file, &format!("{token}\n"), 0o600);
    assert!(start().status.success());
    let status = env.qrp(&["status"]);
    assert!(
        status.contains("remote-token: every call needs it"),
        "{status}"
    );
    let host = "Host: mac.example.ts.net:8443\r\n";
    let with = |authorization: &str| format!("{host}Authorization: {authorization}\r\n");
    for (method, path) in [
        ("GET", "/api/health"),
        ("GET", "/api/strategies"),
        ("GET", "/api/setup"),
        ("POST", "/mcp"),
        ("GET", "/"),
    ] {
        for headers in [
            host.to_owned(),
            with("Bearer "),
            with(&format!("Bearer {token}x")),
            with(&format!("Bearer {}", &token[1..])),
            with(&format!("Basic {token}")),
            with(token),
        ] {
            let (status, text) = remote(method, path, &headers, "");
            assert_eq!(status, 401, "{method} {path} {headers:?}");
            assert!(text.contains("REMOTE_TOKEN_NEEDED"), "{text}");
            assert!(!text.contains(token), "{text}");
        }
    }
    let good = with(&format!("Bearer {token}"));
    assert_eq!(remote("GET", "/api/health", &good, "").0, 200);
    assert_eq!(
        remote("GET", "/api/health", &with(&format!("bearer {token}")), "").0,
        200
    );
    assert_eq!(remote("GET", "/api/setup", &good, "").0, 403);
    let (status, text) = remote(
        "POST",
        "/mcp",
        &format!("{good}Content-Type: application/json\r\n"),
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
    );
    assert_eq!(status, 200);
    assert!(text.contains("\"name\":\"strategy_list\""), "{text}");
    // The host is still checked first, and the screen's port asks for no token.
    assert_eq!(
        remote(
            "GET",
            "/api/health",
            &format!("Host: other.example.ts.net:8443\r\nAuthorization: Bearer {token}\r\n"),
            ""
        )
        .0,
        403
    );
    assert_eq!(env.call("GET", "/api/setup", None).0, 200);
    // Neither log holds the token.
    for log in ["logs/service.log", "logs/remote.log"] {
        let text = fs::read_to_string(env.home().join(log)).unwrap();
        assert!(!text.contains(token), "{log}");
    }
    assert!(
        service_log().contains("every call needs the remote-token"),
        "{}",
        service_log()
    );

    // An http origin is loopback only and never without a token.
    env.qrp(&["stop"]);
    fs::remove_file(&token_file).unwrap();
    let client_port = 9000 + remote_port % 1000;
    fs::write(
        &entry,
        format!("{remote_port} http://127.0.0.1:{client_port}\n"),
    )
    .unwrap();
    assert!(!start().status.success());
    assert!(service_log().contains("needs a token"), "{}", service_log());
    put_remote_token(&token_file, token, 0o600);
    assert!(start().status.success());
    let status = env.qrp(&["status"]);
    assert!(
        status.contains(&format!(
            "remote: 127.0.0.1:{remote_port} for http://127.0.0.1:{client_port} (read at start"
        )),
        "{status}"
    );
    let local = format!("Host: 127.0.0.1:{client_port}\r\nAuthorization: Bearer {token}\r\n");
    assert_eq!(remote("GET", "/api/health", &local, "").0, 200);
    assert_eq!(
        remote(
            "GET",
            "/api/health",
            &format!("{local}Origin: http://127.0.0.1:{client_port}\r\n"),
            ""
        )
        .0,
        200
    );
    for headers in [
        // Another page in a browser of the same machine, another name for it, another port.
        format!("{local}Origin: https://127.0.0.1:{client_port}\r\n"),
        format!("{local}Origin: http://evil.example\r\n"),
        format!("Host: localhost:{client_port}\r\nAuthorization: Bearer {token}\r\n"),
        format!("Host: 127.0.0.1:{remote_port}0\r\nAuthorization: Bearer {token}\r\n"),
    ] {
        assert_eq!(
            remote("GET", "/api/health", &headers, "").0,
            403,
            "{headers:?}"
        );
    }
    assert_eq!(
        remote(
            "GET",
            "/api/health",
            &format!("Host: 127.0.0.1:{client_port}\r\n"),
            ""
        )
        .0,
        401
    );
}

#[test]
fn the_mcp_registration_it_shows_starts_a_working_mcp_server() {
    let env = Env::start();
    let config = env.ok("GET", "/api/mcp", None);
    assert_eq!(
        config["env"]["QUANTSDIG_HOME"],
        env.home().display().to_string()
    );
    // The command and arguments as an AI client runs them: the server answers `initialize`.
    let mut child = Command::new(config["command"].as_str().unwrap())
        .args(
            config["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a.as_str().unwrap()),
        )
        .env(
            "QUANTSDIG_HOME",
            config["env"]["QUANTSDIG_HOME"].as_str().unwrap(),
        )
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2024-11-05","capabilities":{{}},"clientInfo":{{"name":"t","version":"0"}}}}}}"#
    )
    .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    drop(stdin);
    child.wait().unwrap();
    let answer: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(answer["id"], 1, "{line}");
    assert!(answer["result"]["serverInfo"].is_object(), "{line}");
    env.qrp(&["stop"]);
}

/// The tick benchmark started from the screen's door runs to its end (2026-12-19: it stood
/// still at the 36th bar, its child's standard error unread and the pipe full of the log
/// lines of the judgements): all 120 bars are judged and the report is the last run's.
#[test]
fn the_tick_benchmark_started_by_the_service_runs_to_its_end() {
    let env = Env::start();
    let (status, body) = env.call("POST", "/api/bench", Some(json!({"bench": "fx-tick-1"})));
    assert_eq!(status, 202, "{body}");
    let begun = Instant::now();
    let state = loop {
        let (_, state) = env.call("GET", "/api/bench", None);
        if state["running"].is_null() {
            break state;
        }
        assert!(
            begun.elapsed() < Duration::from_secs(300),
            "still running: {}",
            state["running"]
        );
        thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(state["error"], Value::Null);
    assert_eq!(
        (&state["last"]["bench"], &state["last"]["signals"]),
        (&json!("fx-tick-1"), &json!(120))
    );
}

/// The binary keeps the features of `docs/release/shut.json` shut as it was built: the build
/// handed out to other people (`--features handed-out`, `scripts/make-dist.sh --handed-out`)
/// answers 404 `FEATURE_SHUT` on the API of each feature the list names (and on a QQL query of
/// its assets) and names them in `/api/health`; any other build (the one of one's own machine)
/// shuts nothing. In the handed-out build a home that names a feature in `open-features` opens
/// it again. The list is read from the file, so the test holds whatever it names (nothing, since
/// the crypto feature was opened on 2026-12-22). Run in both builds: `cargo test -p qrp-cli
/// --test setup_api shut` and the same with `--features handed-out`.
#[test]
fn the_binary_keeps_the_shut_features_shut_as_it_was_built() {
    let list: Value = serde_json::from_str(
        &fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/release/shut.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let features = list["shut"].as_array().unwrap();
    let names: Vec<&str> = features
        .iter()
        .map(|f| f["feature"].as_str().unwrap())
        .collect();
    let env = Env::start();
    let headers = format!("Host: 127.0.0.1:{}\r\n", env.port);
    let json_headers = format!("{headers}Content-Type: application/json\r\n");
    let health = |env: &Env| {
        let (status, _, text) = env.raw("GET", "/api/health", &headers, "");
        assert_eq!(status, 200, "{text}");
        serde_json::from_str::<Value>(&text).unwrap()
    };
    // The doors of the shut features: the first segment of each API, and a QQL trial of each
    // asset (its path, `/api/qql/run`, is not the feature's).
    let doors = |env: &Env, shut: bool| {
        for feature in features {
            let apis = feature["api"].as_array().cloned().unwrap_or_default();
            for api in apis.iter().filter_map(Value::as_str) {
                let (status, _, text) = env.raw("GET", &format!("/api/{api}/ping"), &headers, "");
                assert_eq!(
                    text.contains("FEATURE_SHUT"),
                    shut,
                    "{api}: {status} {text}"
                );
            }
            // A Strategy that declares an import of the feature (`import alt …`).
            let imports = feature["imports"].as_array().cloned().unwrap_or_default();
            for kind in imports.iter().filter_map(Value::as_str) {
                let script = format!(
                    "import primary jquants.equity.daily as c\nimport {kind} x.y.v1 key K as f\nentry(f.v > 0)"
                );
                let trial = json!({"query": {"kind": "instruments",
                    "strategy": {"definition": {"script": script}}}})
                .to_string();
                let (status, _, text) = env.raw("POST", "/api/qql/run", &json_headers, &trial);
                assert_eq!(
                    text.contains("FEATURE_SHUT"),
                    shut,
                    "import {kind}: {status} {text}"
                );
            }
            let assets = feature["assets"].as_array().cloned().unwrap_or_default();
            for asset in assets.iter().filter_map(Value::as_str) {
                let trial =
                    json!({"query": {"kind": "fx_trial", "asset": format!("{asset}btcjpy.m1"),
                    "frame": "m1", "spread_bps": 20, "from": "2026-11-23", "to": "2026-11-24",
                    "slippage_bps": 0, "carry_bps_per_day": 4,
                    "long": {"entry": "m.close > 1", "max_bars": 2}}})
                    .to_string();
                let (status, _, text) = env.raw("POST", "/api/qql/run", &json_headers, &trial);
                assert_eq!(
                    text.contains("FEATURE_SHUT"),
                    shut,
                    "{asset}: {status} {text}"
                );
            }
        }
    };
    if cfg!(feature = "handed-out") {
        doors(&env, true);
        assert_eq!(health(&env)["shut"], json!(names));
        if !names.is_empty() {
            // The home opens them again by name; the Service reads the file when it starts.
            fs::write(
                env.home().join("open-features"),
                format!("{}\n", names.join("\n")),
            )
            .unwrap();
            env.qrp(&["stop"]);
            env.qrp(&["start"]);
            doors(&env, false);
            assert_eq!(health(&env)["shut"], json!([]));
        }
    } else {
        doors(&env, false);
        assert_eq!(health(&env)["shut"], json!([]));
    }
}

/// Crypto is seen without orders in every build, the one handed out included (the user's
/// decision 2026-12-22): its API answers, no door of it orders (a crypto symbol is not a pair
/// of the order doors, and there is no order, position, mark or book beside the crypto API),
/// and what runs on its own (the follow of the bars, the capture of the trades, the signals)
/// is off in a home that did not turn it on.
#[test]
fn crypto_is_seen_without_orders_and_nothing_of_it_runs_until_a_person_turns_it_on() {
    let env = Env::start();
    let headers = format!(
        "Host: 127.0.0.1:{}\r\nContent-Type: application/json\r\n",
        env.port
    );
    let get = |path: &str| {
        let (status, _, text) = env.raw("GET", path, &headers, "");
        assert!(!text.contains("FEATURE_SHUT"), "{path}: {text}");
        (
            status,
            serde_json::from_str::<Value>(&text).unwrap_or(Value::Null),
        )
    };
    let (status, symbols) = get("/api/crypto/symbols");
    assert_eq!(status, 200, "{symbols}");
    assert_eq!(symbols["pairs"].as_array().unwrap().len(), 3);
    // Off until a person starts it.
    let (_, follow) = get("/api/crypto/follow");
    assert_eq!(
        (&follow["on"], &follow["pairs"]),
        (&json!(false), &json!([]))
    );
    let (_, capture) = get("/api/crypto/ticks/capture");
    assert_eq!(capture["capturing"], json!(false));
    let (_, watch) = get("/api/crypto/watch");
    assert_eq!(watch["pairs"], json!({}));
    // No door of an order beside the crypto API: not found, whatever the method.
    for door in [
        "orders",
        "positions",
        "auto",
        "auto/outcomes",
        "book",
        "BTC_JPY/orders",
    ] {
        for method in ["GET", "POST", "PUT", "DELETE"] {
            let (status, _, text) = env.raw(method, &format!("/api/crypto/{door}"), &headers, "{}");
            assert!(
                status == 404 && text.contains("NOT_FOUND") && !text.contains("FEATURE_SHUT"),
                "{method} {door}: {status} {text}"
            );
        }
    }
    // The doors of the currency orders do not take a crypto symbol as a pair.
    let (status, _, text) = env.raw(
        "PUT",
        "/api/fx/watch/BTC_JPY/s1",
        &headers,
        r#"{"human_confirmed": true}"#,
    );
    assert!(
        status == 404 && text.contains("FX_PAIR_NOT_FOUND"),
        "{status} {text}"
    );
    for path in [
        "/api/fx/orders",
        "/api/fx/positions",
        "/api/fx/auto",
        "/api/fx/book",
    ] {
        let (status, _, text) = env.raw(
            "POST",
            path,
            &headers,
            r#"{"account": "1", "pair": "BTC_JPY", "side": "BUY", "size": 1}"#,
        );
        assert!(
            (400..500).contains(&status) && !text.contains("\"ok\""),
            "{path}: {status} {text}"
        );
    }
}
