//! The older direct moomoo read (docs/spec/live.md), for the accounts saved before providers:
//! the buying power and the holdings, through OpenD, by a python helper that only reads.
//! Built only with the feature `direct-read`: a dist for other people does not carry it
//! (runtime.md §1.1).

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use qrp_engine::Decimal;
use qrp_strategy::live::{
    Broker, BrokerError, BrokerHolding, Capabilities, OrderRecord, OrderRequest,
};
use serde_json::{Value, json};

const MOOMOO_READ: &str = include_str!("../bridge/moomoo_read.py");

fn drain(pipe: Option<impl std::io::Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

pub(super) struct Read {
    pub(super) power: Decimal,
    pub(super) cash: Option<Decimal>,
    pub(super) holdings: Vec<BrokerHolding>,
}

/// moomoo through OpenD (GUI version, 127.0.0.1:11111 by default), by a python helper that
/// only reads. `place` and `cancel` are refused until the ordering step is approved.
pub struct MoomooBroker {
    pub host: String,
    pub port: u16,
    /// moomoo's `acc_id`; none picks the only real account, or refuses when there are several.
    pub acc_id: Option<u64>,
}

/// How long OpenD may take before the check gives up (the HTTP worker is held meanwhile).
const READ_TIMEOUT: Duration = Duration::from_secs(30);

impl MoomooBroker {
    pub(super) fn read(&self) -> Result<Read, BrokerError> {
        let fail = |code, message: String| BrokerError { code, message };
        let mut child = Command::new("python3")
            .arg("-I")
            .arg("-c")
            .arg(MOOMOO_READ_LOADER)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| fail("PYTHON_MISSING", format!("python3 を起動できません: {e}")))?;
        let input = json!({"host": self.host, "port": self.port, "acc_id": self.acc_id, "script": MOOMOO_READ});
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| fail("CONNECT", "no stdin".into()))?;
        stdin
            .write_all(input.to_string().as_bytes())
            .map_err(|e| fail("CONNECT", e.to_string()))?;
        drop(stdin);
        // The pipes are drained on threads, so a full pipe never stalls the helper.
        let (out, err) = (drain(child.stdout.take()), drain(child.stderr.take()));
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if started.elapsed() > READ_TIMEOUT => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(fail(
                        "TIMEOUT",
                        format!(
                            "OpenD から {} 秒以内に応答がありません。OpenD が起動・ログイン済みか確かめてください",
                            READ_TIMEOUT.as_secs()
                        ),
                    ));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return Err(fail("CONNECT", e.to_string())),
            }
        }
        let stdout = out.join().unwrap_or_default();
        let stderr = err.join().unwrap_or_default();
        parse(&stdout).map_err(|e| {
            if e.code == "BAD_REPLY" {
                fail("BAD_REPLY", format!("{}: {}", e.message, stderr.trim()))
            } else {
                e
            }
        })
    }
}

/// Runs the helper with the arguments in the first stdin line and nothing else on stdin.
const MOOMOO_READ_LOADER: &str = "import json,sys\nd=json.loads(sys.stdin.readline())\nsys.stdin=__import__('io').StringIO(json.dumps({k:v for k,v in d.items() if k!='script'}))\nexec(compile(d['script'],'moomoo_read','exec'))";

fn parse(stdout: &str) -> Result<Read, BrokerError> {
    let bad_reply = |m: &str| BrokerError {
        code: "BAD_REPLY",
        message: m.to_owned(),
    };
    // The helper's reply is the last line; anything printed before it is a log.
    let last = stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    let value: Value = serde_json::from_str(last).map_err(|_| bad_reply("応答を読めません"))?;
    if value["ok"] != true {
        let code = match value["code"].as_str() {
            Some("MOOMOO_API_MISSING") => "MOOMOO_API_MISSING",
            Some("ACCOUNT_AMBIGUOUS") => "ACCOUNT_AMBIGUOUS",
            Some("CONNECT") => "CONNECT",
            _ => "BROKER_ERROR",
        };
        return Err(BrokerError {
            code,
            message: value["message"].as_str().unwrap_or("").to_owned(),
        });
    }
    let money = |v: &Value| -> Option<Decimal> {
        match v {
            Value::Number(n) => n.to_string().parse().ok(),
            Value::String(s) => s.parse().ok(),
            _ => None,
        }
    };
    let power = money(&value["power"]).ok_or_else(|| bad_reply("買付余力(power)が読めません"))?;
    let rows = value["holdings"]
        .as_array()
        .ok_or_else(|| bad_reply("保有(holdings)の応答がありません"))?;
    let mut holdings = Vec::new();
    for row in rows {
        let (Some(code), Some(shares)) = (row["code"].as_str(), row["shares"].as_u64()) else {
            return Err(bad_reply("保有の行が読めません"));
        };
        if shares > 0 {
            holdings.push(BrokerHolding {
                instrument: code.trim_start_matches("JP.").to_owned(),
                shares,
            });
        }
    }
    Ok(Read {
        power,
        cash: money(&value["cash"]),
        holdings,
    })
}

impl Broker for MoomooBroker {
    fn capabilities(&self) -> Capabilities {
        // The API rejected a 1-share order (2026-10-30); odd lots stay off until confirmed.
        Capabilities {
            min_unit: 100,
            odd_lot: false,
        }
    }

    fn buying_power(&self) -> Result<Decimal, BrokerError> {
        self.read().map(|r| r.power)
    }

    fn holdings(&self) -> Result<Vec<BrokerHolding>, BrokerError> {
        self.read().map(|r| r.holdings)
    }

    fn place(&self, _: &OrderRequest) -> Result<OrderRecord, BrokerError> {
        Err(read_only())
    }

    fn cancel(&self, _: &str) -> Result<OrderRecord, BrokerError> {
        Err(read_only())
    }

    fn orders(&self) -> Result<Vec<OrderRecord>, BrokerError> {
        Err(read_only())
    }
}

fn read_only() -> BrokerError {
    BrokerError {
        code: "READ_ONLY_STAGE",
        message: "発注は未承認の段階です(読み取り専用)".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_helper_reply() {
        let read = parse(
            r#"{"ok":true,"power":"1234567.5","cash":1000000,"holdings":[{"code":"JP.9432","shares":100},{"code":"JP.7203","shares":0}]}"#,
        )
        .unwrap();
        assert_eq!(read.power.to_string(), "1234567.5");
        assert_eq!(
            read.holdings,
            [BrokerHolding {
                instrument: "9432".into(),
                shares: 100
            }]
        );
    }

    #[test]
    fn helper_errors_keep_their_code() {
        let e = parse(r#"{"ok":false,"code":"MOOMOO_API_MISSING","message":"x"}"#)
            .err()
            .unwrap();
        assert_eq!(e.code, "MOOMOO_API_MISSING");
        assert_eq!(parse("garbage").err().unwrap().code, "BAD_REPLY");
        assert_eq!(
            parse(r#"{"ok":true,"holdings":[]}"#).err().unwrap().code,
            "BAD_REPLY"
        );
    }

    #[test]
    fn logs_before_the_reply_are_ignored() {
        let read =
            parse("OpenD connecting...\n{\"ok\":true,\"power\":1,\"holdings\":[]}\n").unwrap();
        assert_eq!(read.power.to_string(), "1");
    }

    #[test]
    fn the_broker_never_orders_in_this_stage() {
        let broker = MoomooBroker {
            host: "127.0.0.1".into(),
            port: 11111,
            acc_id: None,
        };
        assert_eq!(broker.capabilities().unit(), 100);
        assert_eq!(broker.cancel("x").err().unwrap().code, "READ_ONLY_STAGE");
    }
}
