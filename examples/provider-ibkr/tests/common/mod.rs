//! 子プロセスとして起動して、標準入出力の1行1JSONで話すための道具(テスト用)。

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub struct Proc {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Value>,
    next_id: u64,
    /// 応答より先に届いた通知・他のidの応答。
    pub pending: Vec<Value>,
}

impl Proc {
    pub fn start(args: &[&str]) -> Proc {
        let mut child = Command::new(env!("CARGO_BIN_EXE_qrp-provider-ibkr"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let v: Value = serde_json::from_str(&line)
                    .unwrap_or_else(|_| panic!("標準出力にJSON以外がある: {line}"));
                if tx.send(v).is_err() {
                    return;
                }
            }
        });
        Proc {
            child,
            stdin,
            lines,
            next_id: 0,
            pending: Vec::new(),
        }
    }

    /// 要求を送り、同じ id の応答を待つ。
    pub fn call(&mut self, method: &str, params: Value, within: Duration) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let line = json!({"id": id, "method": method, "params": params});
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{line}").unwrap();
        stdin.flush().unwrap();
        let deadline = Instant::now() + within;
        loop {
            if let Some(i) = self.pending.iter().position(|v| v["id"] == id) {
                return self.pending.remove(i);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(v) if v["id"] == id => return v,
                Ok(v) => self.pending.push(v),
                Err(_) => panic!("{method} の応答が{within:?}以内に来ない"),
            }
        }
    }

    /// 条件に合う通知(`event` を持つ行)を待つ。
    pub fn wait_event(&mut self, within: Duration, f: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + within;
        loop {
            if let Some(i) = self
                .pending
                .iter()
                .position(|v| v.get("event").is_some() && f(v))
            {
                return self.pending.remove(i);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(v) if v.get("event").is_some() && f(&v) => return v,
                Ok(v) => self.pending.push(v),
                Err(_) => panic!("通知が{within:?}以内に来ない"),
            }
        }
    }

    /// 標準入力を閉じて(EOF)、プロセスが終わるのを待つ。
    pub fn close_and_wait(mut self) -> Option<i32> {
        drop(self.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(Some(status)) = self.child.try_wait() {
                return status.code();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        None
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn hello(stage: u64) -> Value {
    json!({"protocol": {"min": "0.1", "max": "0.1"}, "client": {"name": "test", "version": "0"}, "stage": stage})
}
