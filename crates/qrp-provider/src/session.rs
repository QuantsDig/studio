//! プロバイダとの1回の接続(provider.md §2・§7)。
//!
//! 作る(`open`)と、起動(spawn)または接続(attach)から `hello`・`spec` までを済ませる。
//! 切れたら `Session` は使えなくなり、作り直すのは上位(接続管理)の仕事。
//! 読みは別スレッドで読み切る(背圧で標準出力を止めない)。

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::manifest::{Manifest, Transport};
use crate::protocol::{
    Event, Incoming, MAX_LINE_BYTES, ProviderError, Range, Version, encode_request, parse_line,
    read_line_limited,
};
use crate::time::{now_unix, parse_rfc3339_utc};

/// QRP が話せる Provider Spec の範囲。
pub const SUPPORTED: Range = Range {
    min: Version::new(0, 1),
    max: Version::new(0, 2),
};

#[derive(Clone, Debug)]
pub struct Options {
    /// `hello.client.version`(QRP のリリース版)。
    pub client_version: String,
    /// この接続で許す最大の段階(0〜4)。読み取りだけなら 1。
    pub stage: u8,
    pub handshake_timeout: Duration,
    pub call_timeout: Duration,
    /// 溜めておく通知の数。超えたら古いものを捨て、`stale` にする(取り直しで補う)。
    pub event_capacity: usize,
    /// `shutdown` の応答と、子プロセスの終了を待つ長さ。超えたら強制終了。
    pub close_grace: Duration,
    /// 同梱のプロバイダ(リリースの `plugins/` の宣言)なら true。区切りのないコマンド名を、まず
    /// QRP の実行ファイルの隣で探す。利用者が置いた宣言は false で、書いたとおり `PATH` から探す
    /// (同梱の新しい版が、手で入れた版の代わりに起動されないように)。
    pub beside_qrp: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            client_version: "dev".into(),
            stage: 1,
            handshake_timeout: Duration::from_secs(10),
            call_timeout: Duration::from_secs(30),
            event_capacity: 1024,
            close_grace: Duration::from_secs(2),
            beside_qrp: false,
        }
    }
}

#[derive(Debug)]
pub enum SessionError {
    /// 起動・接続ができない。
    Launch(String),
    /// 版の範囲が重ならない(`ATTENTION` の理由 `PROTOCOL_MISMATCH`)。`provider` は分かれば相手の範囲。
    ProtocolMismatch {
        ours: Range,
        provider: Option<Range>,
    },
    /// 動いているプロバイダの版(`hello.provider.version`)が、承認した宣言の `version` と違う
    /// (`ATTENTION` の理由 `VERSION_MISMATCH`)。置き直す前の版の常駐が残っているとき。
    VersionMismatch {
        declared: String,
        running: String,
    },
    /// 握手中に相手が失敗を返した。
    Provider(ProviderError),
    /// `spec` に必須の欄がない・形が違う。
    SpecInvalid(Vec<String>),
    /// 握手が時間内に終わらない。
    Timeout,
    /// 握手の途中で切れた。
    Closed(String),
    Manifest(String),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionError::Launch(m) => write!(f, "cannot start or connect: {m}"),
            SessionError::ProtocolMismatch { ours, provider } => match provider {
                Some(p) => write!(
                    f,
                    "protocol mismatch: QuantsDig {}-{}, provider {}-{}",
                    ours.min, ours.max, p.min, p.max
                ),
                None => write!(f, "protocol mismatch: QuantsDig {}-{}", ours.min, ours.max),
            },
            SessionError::VersionMismatch { declared, running } => write!(
                f,
                "承認した宣言は版 {declared} ですが、動いているプロバイダは版 {running} です(前の版が動いたままなら、止めてから、始め直してください)"
            ),
            SessionError::Provider(e) => write!(f, "provider refused the handshake: {e}"),
            SessionError::SpecInvalid(list) => write!(f, "spec is invalid: {}", list.join(", ")),
            SessionError::Timeout => f.write_str("the handshake timed out"),
            SessionError::Closed(m) => write!(f, "the connection closed during the handshake: {m}"),
            SessionError::Manifest(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for SessionError {}

/// `Session::open` の失敗。起動した子プロセスが標準エラーに書いたものがあれば添える(診断用)。
#[derive(Debug)]
pub struct OpenFailure {
    pub error: SessionError,
    pub stderr_tail: Vec<String>,
}

impl fmt::Display for OpenFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(f)
    }
}

impl std::error::Error for OpenFailure {}

impl From<SessionError> for OpenFailure {
    fn from(error: SessionError) -> Self {
        Self {
            error,
            stderr_tail: Vec::new(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum CallError {
    /// プロバイダが失敗を返した。
    Provider(ProviderError),
    /// 応答がない(結果は不明。書き込み系は再送せず、一覧で確かめる。provider.md §5.3)。
    Timeout,
    /// 接続が切れている。理由つき。
    Closed(String),
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CallError::Provider(e) => write!(f, "{e}"),
            CallError::Timeout => f.write_str("timed out"),
            CallError::Closed(m) => write!(f, "closed: {m}"),
        }
    }
}

impl std::error::Error for CallError {}

/// `hello` の応答から読んだ事実。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hello {
    pub protocol: Version,
    pub provider_name: String,
    pub provider_version: String,
    pub epoch: String,
    /// 常駐するプロバイダのプロセスの識別(再起動を見分ける)。
    pub instance: Option<Instance>,
    /// プロバイダの時計 − QRP の時計(秒)。握手の往復の遅れを含む。
    pub clock_skew_s: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instance {
    pub id: String,
    pub started_at: String,
}

/// 通知の欠けなどの数え。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// `seq` の穴の数(提供側が落とした通知)。
    pub seq_holes: u64,
    /// 溜めきれずに捨てた通知。
    pub dropped: u64,
    /// どの要求にも対応しない応答。
    pub unexpected_responses: u64,
}

/// A request that has been sent and not answered.
struct Waiting {
    reply: Sender<Result<Value, ProviderError>>,
    /// Whether this call excuses the `ping`s that cannot be answered meanwhile (see [`Session::busy`]).
    excuses: bool,
    /// When the call's own time is up.
    deadline: Instant,
    /// An order (sent, cancelled or amended): while one is in flight, nothing is excused.
    order: bool,
    /// When it was sent, and whether it is a call that counts as evidence about the provider (every call but `ping`).
    sent: Instant,
    counts: bool,
}

/// The calls that take long by their nature (they read a stretch of data, page by page: the provider cuts them at a time of
/// its own and answers with a cursor), and so excuse the `ping`s that a provider handling one request at a time cannot answer
/// meanwhile. No other call does: a provider that stopped is found in the time it always was, and a call after it is refused
/// at once and not sent into it (an order above all).
fn excuses_ping(method: &str) -> bool {
    matches!(method, "data.read" | "market.history")
}

/// A call that sends, cancels or amends an order.
fn is_order(method: &str) -> bool {
    matches!(method, "orders.place" | "orders.cancel" | "orders.amend")
}

type Pending = HashMap<u64, Waiting>;

#[derive(Default)]
struct Tracking {
    epoch: Option<String>,
    last_seq: Option<u64>,
}

struct Shared {
    pending: Mutex<Pending>,
    closed: Mutex<Option<String>>,
    /// Why QuantsDig itself is closing this connection (set when [`Session::close_because`] starts). The end of the
    /// provider's output that follows is then the effect of that, and is not told as the provider's own doing.
    closing: Mutex<Option<String>>,
    /// Until when the provider is given to answer: the time of the oldest call (not a `ping`) that has not been answered, kept
    /// after that call timed out. Only a response (the answer to a request, a `ping`'s included) moves it on, to the
    /// oldest call still waiting, or to none. A call sent while it is set does not renew it, and a notification from the
    /// provider (which a thread of its own may keep sending whatever else is stuck) does not touch it: so what is excused
    /// has an end that does not depend on how the provider behaves or on what calls follow (see [`Session::busy`]).
    owed_until: Mutex<Option<Instant>>,
    events: Mutex<VecDeque<Event>>,
    tracking: Mutex<Tracking>,
    stale: Mutex<bool>,
    counters: Mutex<Counters>,
    stderr_tail: Mutex<VecDeque<String>>,
    capacity: usize,
    /// 最後に1行を受け取った UNIX 秒(応答・通知のどれでも)。0 は一度も受けていない。
    last_rx: AtomicI64,
    /// 通知が届いたことを知らせる先([`Session::set_waker`])。取り出されるまでは1度だけ呼ぶ。
    waker: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    wake_pending: AtomicBool,
}

/// The program to start. For a bundled provider (`beside_qrp`), a bare name (no directory) that
/// sits next to QRP's own binary is that file (a provider shipped with a release, provider.md
/// §10.1); anything else, and every name of a declaration a person placed, is looked up as
/// written (`PATH`).
pub fn program(name: &str, beside_qrp: bool) -> std::ffi::OsString {
    let bare = !name.is_empty() && !name.contains(['/', '\\']);
    if beside_qrp
        && bare
        && let Some(beside) = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join(name)))
        && beside.is_file()
    {
        return beside.into_os_string();
    }
    name.into()
}

/// On Windows, starts a console program without opening a window for it. A provider is a
/// console program and the Service runs without a console (detached, or under the desktop app),
/// so Windows would otherwise give every provider its own console window that stays open. Its
/// stdin/stdout/stderr are pipes either way. Elsewhere, does nothing.
pub fn no_window(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Shared {
    fn close(&self, reason: String) {
        let mut pending = lock(&self.pending);
        let mut closed = lock(&self.closed);
        if closed.is_none() {
            *closed = Some(reason);
        }
        pending.clear();
    }

    /// The provider's output ended (or could not be read). If QuantsDig is closing the connection, that is the reason; the end
    /// of the output is only what followed (the provider's process leaves when it is asked to, or killed after the grace).
    fn ended(&self, what: String) {
        let by_us = lock(&self.closing).clone();
        self.close(match by_us {
            Some(why) => format!("closed by QuantsDig: {why}"),
            None => what,
        });
    }

    fn event(&self, event: Event) {
        {
            let mut tracking = lock(&self.tracking);
            let mut stale = false;
            match &tracking.epoch {
                Some(epoch) if *epoch != event.epoch => {
                    // epoch が変わった: 以後の seq は新しい列。状態は問い合わせで取り直す。
                    tracking.epoch = Some(event.epoch.clone());
                    tracking.last_seq = None;
                    stale = true;
                }
                None => tracking.epoch = Some(event.epoch.clone()),
                _ => {}
            }
            match tracking.last_seq {
                Some(last) if event.seq > last + 1 => {
                    lock(&self.counters).seq_holes += event.seq - last - 1;
                    stale = true;
                }
                Some(last) if event.seq <= last => stale = true,
                _ => {}
            }
            tracking.last_seq = Some(event.seq);
            if stale {
                *lock(&self.stale) = true;
            }
        }
        let mut events = lock(&self.events);
        if events.len() >= self.capacity {
            events.pop_front();
            lock(&self.counters).dropped += 1;
            *lock(&self.stale) = true;
        }
        events.push_back(event);
        drop(events);
        if !self.wake_pending.swap(true, Ordering::AcqRel)
            && let Some(wake) = &*lock(&self.waker)
        {
            wake();
        }
    }
}

struct Connected {
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
    conn: Conn,
}

enum Conn {
    Child(Child),
    #[cfg(unix)]
    Uds(std::os::unix::net::UnixStream),
}

pub struct Session {
    shared: Arc<Shared>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    conn: Mutex<Option<Conn>>,
    reader: Mutex<Option<JoinHandle<()>>>,
    stderr_thread: Mutex<Option<JoinHandle<()>>>,
    next_id: AtomicU64,
    options: Options,
    hello: Hello,
    spec: Mutex<Value>,
}

impl Session {
    /// 起動(または接続)して `hello`・`spec` まで済ませる。失敗したら子プロセスも片づける。
    /// 版が重ならないときは、起動する前に `ProtocolMismatch` を返す。
    pub fn open(
        manifest: &Manifest,
        values: &BTreeMap<String, String>,
        options: &Options,
    ) -> Result<Session, OpenFailure> {
        if manifest.protocol.common_max(&SUPPORTED).is_none() {
            return Err(SessionError::ProtocolMismatch {
                ours: SUPPORTED,
                provider: Some(manifest.protocol),
            }
            .into());
        }
        let shared = Arc::new(Shared {
            pending: Mutex::new(HashMap::new()),
            closed: Mutex::new(None),
            closing: Mutex::new(None),
            owed_until: Mutex::new(None),
            events: Mutex::new(VecDeque::new()),
            tracking: Mutex::new(Tracking::default()),
            stale: Mutex::new(false),
            counters: Mutex::new(Counters::default()),
            stderr_tail: Mutex::new(VecDeque::new()),
            capacity: options.event_capacity.max(1),
            last_rx: AtomicI64::new(0),
            waker: Mutex::new(None),
            wake_pending: AtomicBool::new(false),
        });
        let mut stderr_thread = None;
        let Connected {
            reader,
            writer,
            conn,
        } = match &manifest.transport {
            Transport::Stdio => {
                let argv = manifest
                    .command(values)
                    .map_err(|e| SessionError::Manifest(e.0))?
                    .ok_or_else(|| SessionError::Manifest("no command".into()))?;
                let mut command = Command::new(program(&argv[0], options.beside_qrp));
                command.args(&argv[1..]).env_clear();
                // 起動に要る最小のもの(実行ファイルの探索)と、承認済みの provider.json が名指しした変数だけを渡す。
                for key in ["PATH", "SystemRoot"] {
                    if let Some(value) = std::env::var_os(key) {
                        command.env(key, value);
                    }
                }
                for key in &manifest.env_pass {
                    if let Some(value) = std::env::var_os(key) {
                        command.env(key, value);
                    }
                }
                let mut child = no_window(&mut command)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| SessionError::Launch(format!("{}: {e}", argv[0])))?;
                let stdout = child.stdout.take().expect("piped");
                let stdin = child.stdin.take().expect("piped");
                if let Some(stderr) = child.stderr.take() {
                    let shared = Arc::clone(&shared);
                    stderr_thread = Some(thread::spawn(move || drain_stderr(stderr, &shared)));
                }
                Connected {
                    reader: Box::new(stdout),
                    writer: Box::new(stdin),
                    conn: Conn::Child(child),
                }
            }
            Transport::Uds { path } => connect_uds(path)?,
        };
        let reader_shared = Arc::clone(&shared);
        let reader_thread =
            thread::spawn(move || read_loop(BufReader::new(reader), &reader_shared));
        let session = Session {
            shared,
            writer: Mutex::new(Some(writer)),
            conn: Mutex::new(Some(conn)),
            reader: Mutex::new(Some(reader_thread)),
            stderr_thread: Mutex::new(stderr_thread),
            next_id: AtomicU64::new(1),
            options: options.clone(),
            hello: Hello {
                protocol: SUPPORTED.max,
                provider_name: String::new(),
                provider_version: String::new(),
                epoch: String::new(),
                instance: None,
                clock_skew_s: None,
            },
            spec: Mutex::new(Value::Null),
        };
        session.handshake(manifest, values)
    }

    fn handshake(
        mut self,
        manifest: &Manifest,
        values: &BTreeMap<String, String>,
    ) -> Result<Session, OpenFailure> {
        match self.do_handshake(manifest, values) {
            Ok(()) => Ok(self),
            Err(error) => {
                self.close();
                Err(OpenFailure {
                    error,
                    stderr_tail: self.stderr_tail(),
                })
            }
        }
    }

    fn do_handshake(
        &mut self,
        manifest: &Manifest,
        values: &BTreeMap<String, String>,
    ) -> Result<(), SessionError> {
        // The versions both QRP and the placed declaration (which the user approved) name:
        // a provider that speaks a later version than its declaration is held to the declaration.
        let (min, max) = (
            SUPPORTED.min.max(manifest.protocol.min),
            SUPPORTED.max.min(manifest.protocol.max),
        );
        let mut params = json!({
            "protocol": {"min": min.to_string(), "max": max.to_string()},
            "client": {"name": "qrp", "version": self.options.client_version},
            "stage": self.options.stage,
        });
        // The declared secrets the user saved (provider.md §10.1): only in hello, never in the
        // command, the environment or a log.
        let secrets: serde_json::Map<String, Value> = manifest
            .secret_names()
            .into_iter()
            .filter_map(|n| {
                values
                    .get(n)
                    .map(|v| (n.to_string(), Value::from(v.as_str())))
            })
            .collect();
        if !secrets.is_empty() {
            params["secrets"] = Value::Object(secrets);
        }
        let timeout = self.options.handshake_timeout;
        let hello = self
            .call_with("hello", &params, timeout)
            .map_err(|e| match e {
                CallError::Provider(p) if p.code == "PROTOCOL_MISMATCH" => {
                    let range = p
                        .detail
                        .as_ref()
                        .and_then(|d| d.get("provider"))
                        .and_then(|r| serde_json::from_value::<Range>(r.clone()).ok());
                    SessionError::ProtocolMismatch {
                        ours: SUPPORTED,
                        provider: range.or(Some(manifest.protocol)),
                    }
                }
                CallError::Provider(p) => SessionError::Provider(p),
                CallError::Timeout => SessionError::Timeout,
                CallError::Closed(m) => SessionError::Closed(m),
            })?;
        let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_string);
        let mut missing = Vec::new();
        let protocol = text(&hello, "protocol").and_then(|t| Version::parse(&t));
        if protocol.is_none() {
            missing.push("hello.protocol".to_string());
        }
        let provider_name = hello
            .pointer("/provider/name")
            .and_then(Value::as_str)
            .map(str::to_string);
        let provider_version = hello
            .pointer("/provider/version")
            .and_then(Value::as_str)
            .map(str::to_string);
        if provider_name.is_none() || provider_version.is_none() {
            missing.push("hello.provider".to_string());
        }
        let epoch = text(&hello, "epoch");
        if epoch.is_none() {
            missing.push("hello.epoch".to_string());
        }
        if !missing.is_empty() {
            return Err(SessionError::SpecInvalid(missing));
        }
        let (protocol, epoch) = (protocol.expect("checked"), epoch.expect("checked"));
        if !SUPPORTED.contains(protocol) || !manifest.protocol.contains(protocol) {
            return Err(SessionError::ProtocolMismatch {
                ours: SUPPORTED,
                provider: Some(manifest.protocol),
            });
        }
        let provider_version = provider_version.expect("checked");
        // 承認の対象は宣言ファイルで、そこに版が書いてある: 違う版のプロバイダにはつながない。
        if provider_version != manifest.version {
            return Err(SessionError::VersionMismatch {
                declared: manifest.version.clone(),
                running: provider_version,
            });
        }
        let instance = match (
            hello.pointer("/instance/id").and_then(Value::as_str),
            hello
                .pointer("/instance/started_at")
                .and_then(Value::as_str),
        ) {
            (Some(id), Some(started_at)) => Some(Instance {
                id: id.into(),
                started_at: started_at.into(),
            }),
            _ => None,
        };
        let clock_skew_s = text(&hello, "now")
            .and_then(|t| parse_rfc3339_utc(&t))
            .map(|provider_now| provider_now - now_unix());
        lock(&self.shared.tracking).epoch = Some(epoch.clone());
        self.hello = Hello {
            protocol,
            provider_name: provider_name.expect("checked"),
            provider_version,
            epoch,
            instance,
            clock_skew_s,
        };
        let spec = self
            .call_with("spec", &json!({}), timeout)
            .map_err(|e| match e {
                CallError::Provider(p) => SessionError::Provider(p),
                CallError::Timeout => SessionError::Timeout,
                CallError::Closed(m) => SessionError::Closed(m),
            })?;
        let problems = validate_spec(&spec, protocol);
        if !problems.is_empty() {
            return Err(SessionError::SpecInvalid(problems));
        }
        *lock(&self.spec) = spec;
        Ok(())
    }

    pub fn hello(&self) -> &Hello {
        &self.hello
    }

    /// プロバイダから最後に何か(応答・通知)を受け取った UNIX 秒。まだなければ `None`。
    pub fn last_rx_at(&self) -> Option<i64> {
        match self.shared.last_rx.load(Ordering::Relaxed) {
            0 => None,
            at => Some(at),
        }
    }

    /// 最後に取った宣言(`spec`)。
    pub fn spec(&self) -> Value {
        lock(&self.spec).clone()
    }

    /// 宣言を取り直す(再接続の後、`spec.changed` の後)。
    pub fn refresh_spec(&self) -> Result<Value, CallError> {
        let spec = self.call("spec", &json!({}))?;
        let problems = validate_spec(&spec, self.hello.protocol);
        if !problems.is_empty() {
            return Err(CallError::Provider(ProviderError {
                code: "SPEC_INVALID".into(),
                message: problems.join(", "),
                retryable: false,
                needs_human: true,
                detail: None,
            }));
        }
        *lock(&self.spec) = spec.clone();
        Ok(spec)
    }

    pub fn call(&self, method: &str, params: &Value) -> Result<Value, CallError> {
        self.call_with(method, params, self.options.call_timeout)
    }

    pub fn call_with(
        &self,
        method: &str,
        params: &Value,
        timeout: Duration,
    ) -> Result<Value, CallError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        {
            let mut pending = lock(&self.shared.pending);
            if let Some(reason) = lock(&self.shared.closed).clone() {
                return Err(CallError::Closed(reason));
            }
            let sent = Instant::now();
            let deadline = sent + timeout;
            let counts = method != "ping";
            if counts {
                lock(&self.shared.owed_until).get_or_insert(deadline);
            }
            pending.insert(
                id,
                Waiting {
                    reply: tx,
                    excuses: excuses_ping(method),
                    deadline,
                    order: is_order(method),
                    sent,
                    counts,
                },
            );
        }
        let mut line = encode_request(id, method, params);
        line.push('\n');
        let written = {
            let mut writer = lock(&self.writer);
            match writer.as_mut() {
                Some(w) => w.write_all(line.as_bytes()).and_then(|()| w.flush()),
                None => Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed")),
            }
        };
        if let Err(e) = written {
            lock(&self.shared.pending).remove(&id);
            self.shared.close(format!("write failed: {e}"));
            return Err(CallError::Closed(self.closed_reason()));
        }
        match rx.recv_timeout(timeout) {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => Err(CallError::Provider(error)),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                lock(&self.shared.pending).remove(&id);
                Err(CallError::Timeout)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(CallError::Closed(self.closed_reason()))
            }
        }
    }

    fn closed_reason(&self) -> String {
        lock(&self.shared.closed)
            .clone()
            .unwrap_or_else(|| "closed".into())
    }

    /// Whether the pings are to be excused now: a long read ([`excuses_ping`]) has been sent, is not answered and is still within
    /// its own time, no order is in flight, and the time of the oldest call the provider has not answered is not up ([`Session::silent`]).
    /// A provider that handles one request at a time cannot answer a `ping` meanwhile, and that is not a fault of the
    /// connection. The excuse ends at the latest one call time after the provider began to owe an answer, whatever it does
    /// meanwhile (it may go on sending notifications) and whatever calls follow.
    pub fn busy(&self) -> bool {
        self.excused_since(None)
    }

    /// [`Session::busy`] for a `ping` that was sent at `sent`: it is excused only if a long read was already waiting then
    /// (the `ping` stood behind it in the provider's input). `None` asks about now.
    pub fn excused_since(&self, sent: Option<Instant>) -> bool {
        let now = Instant::now();
        let pending = lock(&self.shared.pending);
        if self.silent_at(now) || pending.values().any(|w| w.order) {
            return false;
        }
        pending
            .values()
            .any(|w| w.excuses && w.deadline > now && sent.is_none_or(|sent| w.sent <= sent))
    }

    /// Whether the time of the oldest call the provider has not answered is up, and it has given no answer since. Then one `ping`
    /// that is not answered is enough to end the connection: the time that passed is the evidence the second would have given.
    pub fn silent(&self) -> bool {
        self.silent_at(Instant::now())
    }

    fn silent_at(&self, now: Instant) -> bool {
        lock(&self.shared.owed_until).is_some_and(|until| now >= until)
    }

    /// 切れていれば、その理由。
    pub fn closed(&self) -> Option<String> {
        lock(&self.shared.closed).clone()
    }

    /// 溜まった通知を取り出す(到着順)。
    pub fn take_events(&self) -> Vec<Event> {
        // 下ろしてから取り出す: 取り出したあとに届いた通知は、もう一度知らせる。
        self.shared.wake_pending.store(false, Ordering::Release);
        lock(&self.shared.events).drain(..).collect()
    }

    /// 通知が届いたら呼ぶものを置く。呼ばれるのは、前に呼ばれてから [`Session::take_events`] で
    /// 取り出されるまでに1度だけ(読み手のスレッドで呼ぶので、待たないものにする)。
    pub fn set_waker(&self, wake: Box<dyn Fn() + Send + Sync>) {
        *lock(&self.shared.waker) = Some(wake);
        // 置く前に届いていた分も、すぐ取り出させる。
        if !lock(&self.shared.events).is_empty()
            && !self.shared.wake_pending.swap(true, Ordering::AcqRel)
            && let Some(wake) = &*lock(&self.shared.waker)
        {
            wake();
        }
    }

    /// 通知に欠け(`epoch` の変更、`seq` の穴、溢れ)があったか。読んだら下ろす。立っていたら、状態は問い合わせで取り直す。
    pub fn take_stale(&self) -> bool {
        std::mem::take(&mut *lock(&self.shared.stale))
    }

    pub fn counters(&self) -> Counters {
        *lock(&self.shared.counters)
    }

    /// 標準エラーの最後の数行(起動の失敗の診断用。人が読むログで、秘密を書かない約束)。
    pub fn stderr_tail(&self) -> Vec<String> {
        lock(&self.shared.stderr_tail).iter().cloned().collect()
    }

    /// 閉じる。`shutdown` を送り、標準入力を閉じ(EOF)、待って、終わらなければ強制終了する。何度呼んでもよい。
    pub fn close(&self) {
        self.close_because("the connection is closed");
    }

    /// Notes why QuantsDig is going to close this connection, before it does (the connection may be kept a moment after the
    /// decision). The first reason noted is kept.
    pub fn closing_because(&self, why: &str) {
        lock(&self.shared.closing).get_or_insert_with(|| why.to_owned());
    }

    /// [`Session::close`] with the reason, which a call that is in flight is told (`closed by QuantsDig: <why>`) instead of
    /// the end of the provider's output that follows from closing.
    pub fn close_because(&self, why: &str) {
        self.closing_because(why);
        if self.closed().is_none() {
            let _ = self.call_with("shutdown", &json!({}), self.options.close_grace);
        }
        drop(lock(&self.writer).take());
        let conn = lock(&self.conn).take();
        match conn {
            Some(Conn::Child(mut child)) => {
                let deadline = Instant::now() + self.options.close_grace;
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) => break,
                        Ok(None) if Instant::now() < deadline => {
                            thread::sleep(Duration::from_millis(10))
                        }
                        _ => {
                            let _ = child.kill();
                            let _ = child.wait();
                            break;
                        }
                    }
                }
            }
            #[cfg(unix)]
            Some(Conn::Uds(stream)) => {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
            None => {}
        }
        let why = lock(&self.shared.closing).clone().unwrap_or_default();
        self.shared.close(format!("closed by QuantsDig: {why}"));
        // 子プロセスが終われば標準出力・標準エラーも閉じる。最後の行まで読み切ってから診断に渡す。
        // 孫プロセスがパイプを握ったままでも固まらないよう、待つのは限られた時間だけ。
        for slot in [&self.reader, &self.stderr_thread] {
            if let Some(handle) = lock(slot).take() {
                join_within(handle, Duration::from_secs(1));
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

fn join_within(handle: JoinHandle<()>, limit: Duration) {
    let deadline = Instant::now() + limit;
    while !handle.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    if handle.is_finished() {
        let _ = handle.join();
    }
}

#[cfg(unix)]
fn connect_uds(path: &std::path::Path) -> Result<Connected, SessionError> {
    let stream = std::os::unix::net::UnixStream::connect(path)
        .map_err(|e| SessionError::Launch(format!("{}: {e}", path.display())))?;
    let reader = stream
        .try_clone()
        .map_err(|e| SessionError::Launch(e.to_string()))?;
    let writer = stream
        .try_clone()
        .map_err(|e| SessionError::Launch(e.to_string()))?;
    Ok(Connected {
        reader: Box::new(reader),
        writer: Box::new(writer),
        conn: Conn::Uds(stream),
    })
}

#[cfg(not(unix))]
fn connect_uds(_path: &std::path::Path) -> Result<Connected, SessionError> {
    Err(SessionError::Launch(
        "a Unix domain socket is not available on this OS".into(),
    ))
}

fn read_loop(mut reader: BufReader<Box<dyn Read + Send>>, shared: &Shared) {
    loop {
        match read_line_limited(&mut reader, MAX_LINE_BYTES) {
            Ok(Some(line)) if line.trim().is_empty() => {}
            Ok(Some(line)) => {
                shared.last_rx.store(now_unix(), Ordering::Relaxed);
                match parse_line(&line) {
                    Ok(Incoming::Response { id, result }) => {
                        let waiting = {
                            let mut pending = lock(&shared.pending);
                            let waiting = pending.remove(&id);
                            // An answer: the provider owes since the oldest call still waiting, or owes nothing.
                            *lock(&shared.owed_until) = pending
                                .values()
                                .filter(|w| w.counts)
                                .map(|w| w.deadline)
                                .min();
                            waiting
                        };
                        match waiting {
                            Some(waiting) => {
                                let _ = waiting.reply.send(result);
                            }
                            None => lock(&shared.counters).unexpected_responses += 1,
                        }
                    }
                    Ok(Incoming::Event(event)) => shared.event(event),
                    Err(e) => {
                        shared.close(format!("bad message: {e}"));
                        return;
                    }
                }
            }
            Ok(None) => {
                shared.ended("the provider closed the connection (EOF)".into());
                return;
            }
            Err(e) => {
                shared.ended(format!("read failed: {e}"));
                return;
            }
        }
    }
}

/// The most bytes kept of one line of a provider's stderr (the rest of the line is read and
/// let go of).
const STDERR_LINE_MOST: usize = 8192;

fn drain_stderr(stderr: impl Read, shared: &Shared) {
    stderr_lines(stderr, |line| {
        let mut tail = lock(&shared.stderr_tail);
        if tail.len() >= 20 {
            tail.pop_front();
        }
        tail.push_back(line.chars().take(300).collect());
    });
}

/// Reads `stderr` to its end, line by line. It is read on whatever the provider writes: a
/// line longer than [`STDERR_LINE_MOST`] is cut there, and bytes that are not UTF-8 (a
/// message of the system in the machine's code page) are shown as they can be. Were the
/// reading given up at such a line, the pipe would be closed and the provider's next write to
/// stderr would fail (and end a provider that does not expect that).
fn stderr_lines(stderr: impl Read, mut keep: impl FnMut(&str)) {
    let mut reader = BufReader::new(stderr);
    let mut line: Vec<u8> = Vec::new();
    loop {
        let (used, ended) = {
            let chunk = match reader.fill_buf() {
                Ok(chunk) if !chunk.is_empty() => chunk,
                // The end, or the pipe cannot be read any more.
                _ => return,
            };
            let end = chunk.iter().position(|&b| b == b'\n');
            let part = &chunk[..end.unwrap_or(chunk.len())];
            let room = STDERR_LINE_MOST.saturating_sub(line.len());
            line.extend_from_slice(&part[..part.len().min(room)]);
            (end.map_or(chunk.len(), |at| at + 1), end.is_some())
        };
        reader.consume(used);
        if ended {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            keep(&String::from_utf8_lossy(&line));
            line.clear();
        }
    }
}

/// `spec` の必須の欄の検査(provider.md §3)。足りない・形の違う欄を挙げる。
pub fn validate_spec(spec: &Value, negotiated: Version) -> Vec<String> {
    let mut problems = Vec::new();
    if spec
        .pointer("/provider/name")
        .and_then(Value::as_str)
        .is_none()
    {
        problems.push("provider.name".to_string());
    }
    match spec
        .get("protocol")
        .and_then(|r| serde_json::from_value::<Range>(r.clone()).ok())
    {
        Some(range) if range.contains(negotiated) => {}
        Some(_) => problems.push("protocol (does not contain the negotiated version)".to_string()),
        None => problems.push("protocol".to_string()),
    }
    if spec.get("kind").and_then(Value::as_str) != Some("external") {
        problems.push("kind (an external provider declares \"external\")".to_string());
    }
    if !matches!(
        spec.get("execution").and_then(Value::as_str),
        Some("HUMAN" | "SIMULATED" | "API")
    ) {
        problems.push("execution (HUMAN | SIMULATED | API)".to_string());
    }
    if !spec.get("features").is_some_and(Value::is_object) {
        problems.push("features".to_string());
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::{STDERR_LINE_MOST, SessionError, program, stderr_lines};

    /// The reason told for a version that is not the approved one asks the person to start again: the Service does
    /// not start it again itself.
    #[test]
    fn the_version_mismatch_asks_the_person_to_start_again() {
        let said = SessionError::VersionMismatch {
            declared: "1.0.0".to_owned(),
            running: "0.9.0".to_owned(),
        }
        .to_string();
        assert!(said.contains("1.0.0") && said.contains("0.9.0"), "{said}");
        assert!(said.contains("止めてから、始め直してください"), "{said}");
        assert!(!said.contains("始め直します"), "{said}");
    }

    /// A provider's stderr is read to its end whatever it writes: a line over the most kept
    /// is cut, a line that is not UTF-8 is shown as it can be, and the lines after them are
    /// still read (the pipe is not closed on the provider).
    #[test]
    fn stderr_is_read_on_after_a_long_line_and_after_bytes_that_are_not_text() {
        let mut written = vec![b'x'; 3 * STDERR_LINE_MOST];
        written.extend_from_slice(b"\nbefore \x83\x47 after\r\nlast line\nno newline");
        let mut lines = Vec::new();
        stderr_lines(written.as_slice(), |line| lines.push(line.to_owned()));
        assert_eq!(lines.len(), 3, "{:?}", &lines[1..]);
        assert_eq!(lines[0].len(), STDERR_LINE_MOST);
        assert!(lines[1].starts_with("before ") && lines[1].ends_with(" after"));
        assert_eq!(lines[2], "last line");
    }

    /// A bare name found next to QRP's binary is that file; others are left to `PATH`.
    #[test]
    fn a_program_shipped_beside_qrp_is_found_there() {
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let name = format!("qrp-test-beside-{}", std::process::id());
        let beside = dir.join(&name);
        std::fs::write(&beside, b"").unwrap();
        let found = program(&name, true);
        let placed = program(&name, false);
        std::fs::remove_file(&beside).unwrap();
        assert_eq!(found, beside.into_os_string());
        assert_eq!(placed, std::ffi::OsString::from(&name));
        assert_eq!(program("qrp-no-such-program", true), "qrp-no-such-program");
        assert_eq!(program("sub/x", true), "sub/x");
        assert_eq!(program("", true), "");
    }
}
