//! プロバイダごとの接続の管理(provider.md §6): 状態機械、再接続(待ち間隔を延ばす)、心拍。
//!
//! 管理は1プロバイダにつき1本の専用スレッドで、日次の計算・日バッチとは別に動く
//! (プロバイダの故障が計算を止めない)。画面・API は `status()` を読み、`session()` で
//! 読み取りの呼び出しを行う。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Child;
#[cfg(unix)]
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[cfg(unix)]
use crate::manifest::Transport;
use crate::manifest::{Launch, Manifest};
use crate::protocol::{Event, Version};
use crate::session::{CallError, Instance, OpenFailure, Options, Session, SessionError};
use crate::time::now_unix;

pub type Values = BTreeMap<String, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// 有効にしていない(未承認・まだ始めていない)。
    Disabled,
    /// 起動または接続を試みている(握手を含む)。
    Connecting,
    Ready,
    /// 切れて、待ち間隔を空けて再試行中。
    Reconnecting,
    /// 人の操作が要る、または設定を直すまで続けない(版の不一致など)。
    Attention,
    /// 再起動の予算を使い切った。自動では続けない。
    Failed,
    /// 止めた。
    Stopped,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Disabled => "DISABLED",
            State::Connecting => "CONNECTING",
            State::Ready => "READY",
            State::Reconnecting => "RECONNECTING",
            State::Attention => "ATTENTION",
            State::Failed => "FAILED",
            State::Stopped => "STOPPED",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reason {
    pub code: String,
    pub message: String,
}

/// `session` 通知(provider.md §7)で知った、層ごとの切断の事実。
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub up: bool,
    pub since: Option<String>,
    pub reason: Option<String>,
    pub planned: bool,
    pub needs_human: bool,
}

#[derive(Clone, Debug)]
pub struct Status {
    pub state: State,
    /// この状態になった UNIX 秒。
    pub since: i64,
    /// 最後に何かを受け取った UNIX 秒(切れたあとも残す)。
    pub last_rx_at: Option<i64>,
    pub reason: Option<Reason>,
    pub needs_human: bool,
    pub retryable: bool,
    pub protocol: Option<Version>,
    pub instance: Option<Instance>,
    pub clock_skew_s: Option<i64>,
    /// 層(2=プロバイダ↔ゲートウェイ、3=ゲートウェイ↔会社)ごとの最後の通知。
    pub layers: BTreeMap<u8, Layer>,
    /// 続けて失敗した接続の試行の数(READY で 0 に戻る)。
    pub failures: u32,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub ping_every: Duration,
    pub ping_timeout: Duration,
    /// 続けてこの回数 ping が返らなければ、切れたものとして扱う。
    pub ping_failures: u32,
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    /// spawn のプロバイダが続けて起動に失敗できる回数。超えたら `FAILED`。attach は上限なく待つ。
    pub spawn_failure_budget: u32,
    /// 命令を見に戻る間隔の上限。
    pub tick: Duration,
    /// `providers/<名前>/`(`app/`・`venv/`・`provider.log` を置く場所)。`launch` の `{app}`・`{venv}` と
    /// 起動したプロセスのログがここに入る。`None` なら `launch` は使えない。
    pub place: Option<PathBuf>,
    /// `stop` で、起動したプロセスに終了を頼んで(SIGTERM)から待つ長さ。超えたら強制終了(SIGKILL)。
    pub stop_grace: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ping_every: Duration::from_secs(10),
            ping_timeout: Duration::from_secs(5),
            ping_failures: 2,
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            spawn_failure_budget: 5,
            tick: Duration::from_millis(200),
            place: None,
            stop_grace: Duration::from_secs(5),
        }
    }
}

enum Cmd {
    /// 接続先の値で始める。すでに動いていれば、つなぎ直す。
    Start(Values),
    /// 止める(`STOPPED`)。`end` なら、QRP が起動した常駐プロセスも終わらせる。
    Stop {
        end: bool,
    },
    Shutdown,
    /// 通知が届いた(接続しているときの待ちを、刻みを待たずに起こす)。ほかの待ちでは数えない。
    Wake,
}

/// 接続の外で通知を受ける側(QRP の相場の受け手など)。どれも管理のスレッドから呼ばれるので、
/// 重い仕事はしないで返すこと。
pub trait Listener: Send + Sync {
    /// READY になった直後(つながるたび)。購読(`subscribe`)はここで頼む(仕様 §7: 購読は接続ごと)。
    fn ready(&self, session: &Session);
    /// 通知1件(`session`・`attention` も含む。管理の側の扱いのあと)。
    fn event(&self, event: &Event);
    /// READY の間、管理の刻み(`Config::tick`)ごとに1回。
    fn tick(&self) {}
}

struct Inner {
    listener: Mutex<Option<Arc<dyn Listener>>>,
    manifest: Manifest,
    options: Options,
    /// The stage the next connection says hello with ([`Manager::restage`]); `options.stage`
    /// is the one the manager was made with.
    stage: AtomicU8,
    config: Config,
    status: Mutex<Status>,
    session: Mutex<Option<Arc<Session>>>,
    /// 最後に `start` された接続先の値(接続確認が一時的に開くときに使う)。
    values: Mutex<Values>,
    /// 通知が届いたら [`Cmd::Wake`] を送る先(このスレッドの命令の口)。
    wake: Mutex<Sender<Cmd>>,
}

impl Inner {
    /// The options a connection is opened with now: the manager's, at the stage last set.
    fn options_now(&self) -> Options {
        Options {
            stage: self.stage.load(Ordering::SeqCst),
            ..self.options.clone()
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub struct Manager {
    inner: Arc<Inner>,
    commands: Mutex<Sender<Cmd>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub name: &'static str,
    pub ok: bool,
    pub ms: u64,
    pub detail: Option<String>,
}

/// 接続確認の結果(事実だけ)。
#[derive(Clone, Debug, PartialEq)]
pub struct CheckReport {
    pub at: i64,
    pub ok: bool,
    pub steps: Vec<Step>,
    pub stderr_head: Vec<String>,
}

impl Manager {
    /// 管理のスレッドを作る。`start` を呼ぶまでは何もつながない。
    pub fn new(manifest: Manifest, options: Options, config: Config) -> Manager {
        let (tx, rx) = mpsc::channel();
        let inner = Arc::new(Inner {
            listener: Mutex::new(None),
            manifest,
            stage: AtomicU8::new(options.stage),
            options,
            config,
            status: Mutex::new(Status {
                state: State::Disabled,
                since: now_unix(),
                last_rx_at: None,
                reason: None,
                needs_human: false,
                retryable: false,
                protocol: None,
                instance: None,
                clock_skew_s: None,
                layers: BTreeMap::new(),
                failures: 0,
            }),
            session: Mutex::new(None),
            values: Mutex::new(Values::new()),
            wake: Mutex::new(tx.clone()),
        });
        let worker = Arc::clone(&inner);
        let name = format!("provider-{}", inner.manifest.name);
        let thread = thread::Builder::new()
            .name(name)
            .spawn(move || run(&worker, &rx))
            .expect("spawn the connection thread");
        Manager {
            inner,
            commands: Mutex::new(tx),
            thread: Mutex::new(Some(thread)),
        }
    }

    /// 通知の受け手を置く(次につながったときから。いまつながっていれば、次の刻みでは呼ばれないので
    /// `ready` もここで呼ぶ)。
    /// 受け手を付ける。もうつながっていれば、`ready` を裏のスレッドで呼ぶ(購読の応答待ちで、
    /// 呼び手を止めないため)。
    pub fn listen(&self, listener: Arc<dyn Listener>) {
        *lock(&self.inner.listener) = Some(Arc::clone(&listener));
        if let Some(session) = lock(&self.inner.session).clone() {
            let spawned = std::thread::Builder::new()
                .name("provider-listen".into())
                .spawn(move || listener.ready(&session));
            if let Err(e) = spawned {
                eprintln!("qrp provider: listener not started: {e}");
            }
        }
    }

    pub fn manifest(&self) -> &Manifest {
        &self.inner.manifest
    }

    pub fn start(&self, values: Values) {
        *lock(&self.inner.values) = values.clone();
        let _ = lock(&self.commands).send(Cmd::Start(values));
    }

    /// 利用者の `stop`: 接続を閉じ、QRP が「いなければ起動」で起動した常駐プロセスも終わらせる
    /// (provider.md §10.1。次の `start` が、置き直した版を起動できるように)。利用者が自分で起動した
    /// 常駐は終わらせない。
    pub fn stop(&self) {
        let _ = lock(&self.commands).send(Cmd::Stop { end: true });
    }

    /// Sets the stage connections say hello with (the furthest an account bound to the
    /// provider may go). A stage is said once, at the hello, so a provider that was started
    /// is connected again, its launched process left running, and says the new stage then;
    /// one that is not started says it at its next start. Nothing is done when the stage is
    /// the one already set. Returns whether it changed.
    pub fn restage(&self, stage: u8) -> bool {
        if self.inner.stage.swap(stage, Ordering::SeqCst) == stage {
            return false;
        }
        // One that waits for a person (`Attention`) or gave up (`Failed`) is not started
        // again by this: its next start says the stage.
        let started = matches!(
            lock(&self.inner.status).state,
            State::Connecting | State::Ready | State::Reconnecting
        );
        if started {
            let values = lock(&self.inner.values).clone();
            self.disconnect();
            let _ = lock(&self.commands).send(Cmd::Start(values));
        }
        true
    }

    /// The stage the next connection says hello with.
    pub fn stage(&self) -> u8 {
        self.inner.stage.load(Ordering::SeqCst)
    }

    /// 接続だけを閉じる(起動したプロセスは終わらせない)。
    fn disconnect(&self) {
        let _ = lock(&self.commands).send(Cmd::Stop { end: false });
    }

    pub fn status(&self) -> Status {
        let mut status = lock(&self.inner.status).clone();
        if let Some(session) = lock(&self.inner.session).as_ref() {
            status.last_rx_at = session.last_rx_at().or(status.last_rx_at);
        }
        status
    }

    /// 読み取りの呼び出しに使う接続。`READY` のときだけ。
    pub fn session(&self) -> Option<Arc<Session>> {
        if lock(&self.inner.status).state != State::Ready {
            return None;
        }
        lock(&self.inner.session).clone()
    }

    /// 接続確認。つながっていれば、その接続で `ping` と `spec` の取り直し(二重に起動・接続しない)。
    /// つながっていなければ、一時的に開いて閉じる(spawn は起動→握手→終了、attach は1回だけ接続を試みる)。
    pub fn check(&self) -> CheckReport {
        let inner = &self.inner;
        let mut steps = Vec::new();
        let mut stderr_head = Vec::new();
        let live = self.session();
        let temporary;
        let session: Option<&Session> = match &live {
            Some(session) => Some(session),
            None => {
                let started = Instant::now();
                let values = lock(&inner.values).clone();
                match Session::open(&inner.manifest, &values, &inner.options_now()) {
                    Ok(session) => {
                        steps.push(Step {
                            name: "open",
                            ok: true,
                            ms: ms(started),
                            detail: Some(format!("protocol {}", session.hello().protocol)),
                        });
                        temporary = session;
                        Some(&temporary)
                    }
                    Err(OpenFailure { error, stderr_tail }) => {
                        steps.push(Step {
                            name: "open",
                            ok: false,
                            ms: ms(started),
                            detail: Some(error.to_string()),
                        });
                        stderr_head = stderr_tail;
                        None
                    }
                }
            }
        };
        if let Some(session) = session {
            let started = Instant::now();
            let ping = session.call_with("ping", &json!({}), inner.config.ping_timeout);
            steps.push(Step {
                name: "ping",
                ok: ping.is_ok(),
                ms: ms(started),
                detail: ping.err().map(|e| e.to_string()),
            });
            let started = Instant::now();
            let spec = session.refresh_spec();
            steps.push(Step {
                name: "spec",
                ok: spec.is_ok(),
                ms: ms(started),
                detail: spec.err().map(|e| e.to_string()),
            });
        }
        CheckReport {
            at: now_unix(),
            ok: steps.iter().all(|s| s.ok),
            steps,
            stderr_head,
        }
    }

    /// `install` の `check`(provider.md §10.1)。宣言に `launch` があれば、接続を始めて(いなければ
    /// 起動して)つながるのを待ってから [`Manager::check`] を流す: 準備の途中はまだ誰も起動していない
    /// ので、起動せずに確かめると必ずつながらない。つながらなければ接続を止めて、その理由を返す
    /// (起動したプロセスは止めない)。`launch` のない宣言と、つながっているときは [`Manager::check`]。
    pub fn check_started(&self, values: Values) -> CheckReport {
        let inner = &self.inner;
        let Some(auto) = inner.manifest.auto_start.as_ref() else {
            return self.check();
        };
        if self.session().is_some() {
            return self.check();
        }
        let started = Instant::now();
        let poll = Duration::from_millis(20).min(inner.config.tick);
        let state = || lock(&inner.status).state;
        // 前の試行の状態(FAILED など)を今回のものと取り違えないよう、止まってから始める。
        self.disconnect();
        let stopped = Instant::now() + Duration::from_secs(2);
        while state() != State::Stopped && Instant::now() < stopped {
            thread::sleep(poll);
        }
        self.start(values);
        let deadline = Instant::now()
            + Duration::from_secs(auto.wait_s)
            + inner.options.handshake_timeout
            + Duration::from_secs(1);
        let failure = loop {
            let status = lock(&inner.status).clone();
            match status.state {
                State::Ready => return self.check(),
                State::Reconnecting | State::Attention | State::Failed => {
                    break status.reason.map_or_else(
                        || status.state.as_str().to_owned(),
                        |reason| format!("{}: {}", reason.code, reason.message),
                    );
                }
                State::Disabled | State::Connecting | State::Stopped => {}
            }
            if Instant::now() >= deadline {
                break "起動してから待っても、つながりません".to_owned();
            }
            thread::sleep(poll);
        };
        self.disconnect();
        CheckReport {
            at: now_unix(),
            ok: false,
            steps: vec![Step {
                name: "start",
                ok: false,
                ms: ms(started),
                detail: Some(failure),
            }],
            stderr_head: Vec::new(),
        }
    }
}

fn ms(since: Instant) -> u64 {
    since.elapsed().as_millis() as u64
}

impl Drop for Manager {
    fn drop(&mut self) {
        let _ = lock(&self.commands).send(Cmd::Shutdown);
        if let Some(handle) = lock(&self.thread).take() {
            let _ = handle.join();
        }
    }
}

enum Flow {
    /// 待ちの間に命令が来て、つなぎ直す。
    Restart(Values),
    Stop {
        end: bool,
    },
    Shutdown,
    /// 待ち終えた。
    Elapsed,
}

fn set(inner: &Inner, state: State, reason: Option<Reason>, needs_human: bool, retryable: bool) {
    let mut status = lock(&inner.status);
    if status.state != state {
        status.since = now_unix();
    }
    status.state = state;
    status.reason = reason;
    status.needs_human = needs_human;
    status.retryable = retryable;
}

/// `delay` の間、命令を待つ。[`Cmd::Wake`](前の接続の通知の残り)では起きない。
fn wait(rx: &Receiver<Cmd>, delay: Duration) -> Flow {
    let until = Instant::now() + delay;
    loop {
        match wait_or_wake(rx, until.saturating_duration_since(Instant::now())) {
            Some(flow) => return flow,
            None if Instant::now() >= until => return Flow::Elapsed,
            None => {}
        }
    }
}

/// `delay` の間、命令か通知を待つ。通知(`Wake`)なら None。
fn wait_or_wake(rx: &Receiver<Cmd>, delay: Duration) -> Option<Flow> {
    match rx.recv_timeout(delay) {
        Ok(Cmd::Start(values)) => Some(Flow::Restart(values)),
        Ok(Cmd::Stop { end }) => Some(Flow::Stop { end }),
        Ok(Cmd::Shutdown) | Err(RecvTimeoutError::Disconnected) => Some(Flow::Shutdown),
        Ok(Cmd::Wake) => None,
        Err(RecvTimeoutError::Timeout) => Some(Flow::Elapsed),
    }
}

fn run(inner: &Inner, rx: &Receiver<Cmd>) {
    let mut values: Option<Values> = None;
    let mut failures: u32 = 0;
    // 「いなければ起動」で QRP が起動したプロセス。動いている間は二重に起動しない。終わらせるのは
    // 利用者の `stop` だけ。
    let mut launched: Option<Child> = None;
    loop {
        // 始めていない・止めている間は、命令だけを待つ。
        let Some(current) = values.clone() else {
            match rx.recv() {
                Ok(Cmd::Start(v)) => {
                    values = Some(v);
                    failures = 0;
                }
                Ok(Cmd::Stop { end }) => {
                    let reason = if end {
                        end_launched(inner, &mut launched)
                    } else {
                        None
                    };
                    set(inner, State::Stopped, reason, false, false);
                }
                Ok(Cmd::Shutdown) | Err(_) => return,
                Ok(Cmd::Wake) => {}
            }
            continue;
        };
        lock(&inner.status).failures = failures;
        let reason = lock(&inner.status).reason.clone();
        set(
            inner,
            if failures == 0 {
                State::Connecting
            } else {
                State::Reconnecting
            },
            reason,
            false,
            true,
        );
        let outcome = match Session::open(&inner.manifest, &current, &inner.options_now()) {
            Ok(session) => {
                failures = 0;
                let flow = serve(inner, rx, session);
                if matches!(flow, Flow::Elapsed) {
                    // 切れて待ち終えた: 続けて失敗した数え直しは、ここから。
                    failures = 1;
                }
                flow
            }
            Err(failure) => failed_open(inner, rx, failure, &mut failures, &current, &mut launched),
        };
        match outcome {
            Flow::Restart(v) => {
                values = Some(v);
                failures = 0;
            }
            Flow::Stop { end } => {
                values = None;
                let reason = if end {
                    end_launched(inner, &mut launched)
                } else {
                    None
                };
                set(inner, State::Stopped, reason, false, false);
            }
            Flow::Shutdown => return,
            Flow::Elapsed => {}
        }
    }
}

fn backoff(inner: &Inner, failures: u32) -> Duration {
    let c = &inner.config;
    let factor = 1u32 << failures.saturating_sub(1).min(16);
    (c.backoff_min * factor).min(c.backoff_max)
}

/// 開けなかったとき。続けるなら待ち間隔の後に `Elapsed`、続けないなら命令を待つ。
fn failed_open(
    inner: &Inner,
    rx: &Receiver<Cmd>,
    failure: OpenFailure,
    failures: &mut u32,
    values: &Values,
    launched: &mut Option<Child>,
) -> Flow {
    // 「いなければ起動」が失敗したら、その理由を出す。
    let auto_failure = if matches!(failure.error, SessionError::Launch(_)) {
        match auto_start(inner, rx, values, launched) {
            AutoStart::Absent => None,
            #[cfg(unix)]
            AutoStart::Up => return Flow::Elapsed,
            #[cfg(unix)]
            AutoStart::Flow(flow) => return flow,
            #[cfg(unix)]
            AutoStart::Failed(why) => Some(why),
        }
    } else {
        None
    };
    let auto_failed = auto_failure.is_some();
    let message = auto_failure.unwrap_or_else(|| failure.error.to_string());
    let (code, auto, needs_human) = match &failure.error {
        SessionError::ProtocolMismatch { .. } => ("PROTOCOL_MISMATCH".to_string(), false, true),
        SessionError::VersionMismatch { .. } => ("VERSION_MISMATCH".to_string(), false, true),
        SessionError::SpecInvalid(_) => ("SPEC_INVALID".to_string(), false, true),
        SessionError::Manifest(_) => ("MANIFEST".to_string(), false, true),
        SessionError::Provider(e) => (e.code.clone(), e.retryable || e.needs_human, e.needs_human),
        SessionError::Launch(_) => (
            if inner.manifest.launch() == Launch::Spawn || auto_failed {
                "LAUNCH"
            } else {
                "CONNECT"
            }
            .to_string(),
            true,
            false,
        ),
        SessionError::Timeout => ("TIMEOUT".to_string(), true, false),
        SessionError::Closed(_) => ("CLOSED".to_string(), true, false),
    };
    let reason = Some(Reason { code, message });
    *failures += 1;
    lock(&inner.status).failures = *failures;
    if !auto {
        // 設定か承認が変わるまで続けない。
        set(inner, State::Attention, reason, needs_human, false);
        return idle_until_command(rx);
    }
    if (inner.manifest.launch() == Launch::Spawn || inner.manifest.auto_start.is_some())
        && !needs_human
        && *failures >= inner.config.spawn_failure_budget
    {
        set(inner, State::Failed, reason, false, false);
        return idle_until_command(rx);
    }
    let state = if needs_human {
        State::Attention
    } else {
        State::Reconnecting
    };
    set(inner, state, reason, needs_human, true);
    wait(rx, backoff(inner, *failures))
}

/// 「いなければ起動」の結果。起動するのは unix だけなので(下の `auto_start`)、それ以外では
/// `Absent` しかない。
enum AutoStart {
    /// `launch` がない(または uds でない・場所がない)。今までの待ちに任せる。
    Absent,
    /// ソケットができた。すぐ接続し直す。
    #[cfg(unix)]
    Up,
    /// 待つ間に命令が来た。
    #[cfg(unix)]
    Flow(Flow),
    #[cfg(unix)]
    Failed(String),
}

/// 「いなければ起動」(provider.md §10.1)。つなげなかった(ソケットがない・拒否された)ときだけ、
/// 宣言した `launch` を切り離して起動し、ソケットができるのを待つ。動いているものは起動し直さず、
/// 固まっていても kill しない。常駐側の排他は、プロバイダ側のpidファイルのロックが受け持つ。
#[cfg(unix)]
fn auto_start(
    inner: &Inner,
    rx: &Receiver<Cmd>,
    values: &Values,
    launched: &mut Option<Child>,
) -> AutoStart {
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;

    let (Some(auto), Transport::Uds { path }, Some(place)) = (
        inner.manifest.auto_start.as_ref(),
        &inner.manifest.transport,
        inner.config.place.as_ref(),
    ) else {
        return AutoStart::Absent;
    };
    let wait_s = auto.wait_s;
    let mut alive = false;
    if let Some(child) = launched.as_mut() {
        match child.try_wait() {
            Ok(None) => alive = true,
            Ok(Some(_)) | Err(_) => {
                *launched = None;
                forget_launched(place);
            }
        }
    }
    if alive && path.exists() {
        // ソケットのファイルは bind でできるが、listen までは接続を拒否する。起動直後にこの間へ
        // 当たっただけなら、聞き始めるのを待つ(確かめの接続はすぐ閉じる)。拒否が `wait_s` 秒続くか、
        // 拒否以外の失敗なら、つながらないものとして落とす。
        let deadline = Instant::now() + Duration::from_secs(wait_s);
        loop {
            match UnixStream::connect(path) {
                Ok(_) => return AutoStart::Up,
                Err(e)
                    if e.kind() == std::io::ErrorKind::ConnectionRefused
                        && Instant::now() < deadline => {}
                Err(_) => {
                    return AutoStart::Failed(format!(
                        "起動したプロセスは動いていますが、{} に接続できません",
                        path.display()
                    ));
                }
            }
            match wait(rx, Duration::from_millis(100).min(inner.config.tick)) {
                Flow::Elapsed => {}
                other => return AutoStart::Flow(other),
            }
        }
    }
    if !alive {
        // 拒否されたまま残ったソケットだけを消す(誰かが聞いていれば消さない)。
        if let Err(e) = UnixStream::connect(path)
            && e.kind() == std::io::ErrorKind::ConnectionRefused
        {
            let _ = std::fs::remove_file(path);
        }
        let argv =
            match inner
                .manifest
                .auto_start_command(values, &place.join("app"), &place.join("venv"))
            {
                Ok(Some(argv)) => argv,
                Ok(None) => return AutoStart::Absent,
                Err(e) => return AutoStart::Failed(e.0),
            };
        let spawn = || -> std::io::Result<Child> {
            std::fs::create_dir_all(place)?;
            let log = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(place.join("provider.log"))?;
            let mut command =
                Command::new(crate::session::program(&argv[0], inner.options.beside_qrp));
            command.args(&argv[1..]).env_clear();
            for key in ["PATH", "SystemRoot"] {
                if let Some(value) = std::env::var_os(key) {
                    command.env(key, value);
                }
            }
            for key in &inner.manifest.env_pass {
                if let Some(value) = std::env::var_os(key) {
                    command.env(key, value);
                }
            }
            // SAFETY: setsid は async-signal-safe で、親のメモリには触れない。QRP やログインの
            // 終了・端末の切断が子に届かないよう、新しいセッションとして切り離す。
            unsafe {
                command.pre_exec(|| {
                    if libc::setsid() == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            command
                .current_dir(place)
                .stdin(Stdio::null())
                .stdout(log.try_clone()?)
                .stderr(log)
                .spawn()
        };
        match spawn() {
            Ok(child) => {
                record_launched(place, child.id());
                *launched = Some(child);
            }
            Err(e) => return AutoStart::Failed(format!("{}: {e}", argv[0])),
        }
    }
    let reason = Reason {
        code: "STARTING".into(),
        message: format!(
            "プロバイダを起動しました。{} ができるのを待っています",
            path.display()
        ),
    };
    set(inner, State::Connecting, Some(reason), false, true);
    let deadline = Instant::now() + Duration::from_secs(wait_s);
    loop {
        if path.exists() {
            return AutoStart::Up;
        }
        if let Some(child) = launched.as_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            *launched = None;
            forget_launched(place);
            return AutoStart::Failed(format!(
                "起動したプロセスが終了しました({status})。{} を見てください",
                place.join("provider.log").display()
            ));
        }
        if Instant::now() >= deadline {
            return AutoStart::Failed(format!(
                "{wait_s}秒待っても {} ができません(プロセスは止めていません)",
                path.display()
            ));
        }
        match wait(rx, Duration::from_millis(100).min(inner.config.tick)) {
            Flow::Elapsed => {}
            other => return AutoStart::Flow(other),
        }
    }
}

/// 起動したプロセスの控え(`providers/<名前>/launched.json`): pid と、その開始時刻(`ps` の表示)。
/// Service を起動し直しても、前の Service が起動した常駐を `stop` で終わらせられるようにする。開始時刻は、
/// pid が別のプロセスに使い回されていないことの確かめに使う。
#[cfg(unix)]
const LAUNCHED: &str = "launched.json";

/// pid のプロセスの開始時刻(`ps -o lstart=` の表示)。いなければ `None`。
#[cfg(unix)]
fn started_of(pid: u32) -> Option<String> {
    let out = Command::new("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

#[cfg(unix)]
fn record_launched(place: &std::path::Path, pid: u32) {
    // 開始時刻が読めないときは控えない(確かめられない pid は、後で終わらせない)。
    if let Some(started) = started_of(pid) {
        let _ = std::fs::write(
            place.join(LAUNCHED),
            json!({"pid": pid, "started": started}).to_string(),
        );
    }
}

#[cfg(unix)]
fn forget_launched(place: &std::path::Path) {
    let _ = std::fs::remove_file(place.join(LAUNCHED));
}

/// 控えの pid。そのプロセスが今も同じもの(開始時刻が同じ)のときだけ。
#[cfg(unix)]
fn recorded_launched(place: &std::path::Path) -> Option<u32> {
    let text = std::fs::read_to_string(place.join(LAUNCHED)).ok()?;
    let record: Value = serde_json::from_str(&text).ok()?;
    let pid = u32::try_from(record.get("pid")?.as_u64()?).ok()?;
    let started = record.get("started")?.as_str()?;
    (pid > 1 && started_of(pid).as_deref() == Some(started)).then_some(pid)
}

/// 利用者の `stop`(provider.md §10.1): QRP が起動した常駐プロセスを終わらせる。この Service が起動した
/// 子、または前の Service が起動して控えに残るもの。終了を頼み(SIGTERM)、`stop_grace` 待っても
/// 残れば強制終了(SIGKILL)する。相手は `setsid` で切り離したプロセスグループ。QRP が起動していない
/// 常駐(利用者が自分で起動したもの)には何もしない。終わらせられなかったときだけ、理由を返す。
#[cfg(unix)]
fn end_launched(inner: &Inner, launched: &mut Option<Child>) -> Option<Reason> {
    let place = inner.config.place.as_ref()?;
    let mut child = launched.take();
    if let Some(c) = child.as_mut()
        && !matches!(c.try_wait(), Ok(None))
    {
        child = None;
    }
    let pid = match &child {
        Some(c) => c.id(),
        None => match recorded_launched(place) {
            Some(pid) => pid,
            None => {
                forget_launched(place);
                return None;
            }
        },
    };
    let Ok(group) = libc::pid_t::try_from(pid) else {
        return None;
    };
    let gone = |child: &mut Option<Child>| match child.as_mut() {
        Some(c) => !matches!(c.try_wait(), Ok(None)),
        // 子でないもの(前の Service が起動した)は、シグナル 0 で居るかだけを見る。
        // SAFETY: kill はメモリに触れない。
        None => (unsafe { libc::kill(group, 0) }) != 0,
    };
    let wait_gone = |child: &mut Option<Child>, limit: Duration| {
        let deadline = Instant::now() + limit;
        loop {
            if gone(child) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(20));
        }
    };
    // SAFETY: kill はメモリに触れない。相手は自分のセッション(`setsid`)なので、グループ = その pid。
    unsafe { libc::kill(-group, libc::SIGTERM) };
    let mut ended = wait_gone(&mut child, inner.config.stop_grace);
    if !ended {
        // SAFETY: 同上。
        unsafe { libc::kill(-group, libc::SIGKILL) };
        ended = wait_gone(&mut child, Duration::from_secs(2));
    }
    if ended {
        forget_launched(place);
        return None;
    }
    // 残った: 次の `stop` がもう一度試せるよう、子と控えを持ち続ける。
    *launched = child;
    Some(Reason {
        code: "STOP_FAILED".into(),
        message: format!("起動したプロセス(pid {pid})を終わらせられませんでした"),
    })
}

#[cfg(not(unix))]
fn end_launched(_inner: &Inner, _launched: &mut Option<Child>) -> Option<Reason> {
    None
}

#[cfg(not(unix))]
fn auto_start(
    _inner: &Inner,
    _rx: &Receiver<Cmd>,
    _values: &Values,
    _launched: &mut Option<Child>,
) -> AutoStart {
    AutoStart::Absent
}

fn idle_until_command(rx: &Receiver<Cmd>) -> Flow {
    loop {
        match wait(rx, Duration::from_secs(3600)) {
            Flow::Elapsed => {}
            other => return other,
        }
    }
}

/// READY の間。心拍と通知の取り込みをして、切れる・命令が来るまで居る。
fn serve(inner: &Inner, rx: &Receiver<Cmd>, session: Session) -> Flow {
    let session = Arc::new(session);
    {
        let hello = session.hello();
        let mut status = lock(&inner.status);
        status.protocol = Some(hello.protocol);
        status.instance = hello.instance.clone();
        status.clock_skew_s = hello.clock_skew_s;
        status.layers.clear();
        status.failures = 0;
        status.last_rx_at = session.last_rx_at();
    }
    *lock(&inner.session) = Some(Arc::clone(&session));
    set(inner, State::Ready, None, false, false);
    let listener = || lock(&inner.listener).clone();
    if let Some(listener) = listener() {
        listener.ready(&session);
    }
    let mut next_ping = Instant::now() + inner.config.ping_every;
    let mut missed = 0u32;
    let mut attention_from_event = false;
    // 通知が届いたら、刻み(tick)を待たずに受け手へ渡す(2026-11-28、ユーザーの要望: バッファリングせず、中継(リレー)のような作りにして、最短で QRP に届ける)。刻みは、通知のないときの見回りの間隔のまま。
    let mut last_tick = Instant::now();
    let waker = lock(&inner.wake).clone();
    session.set_waker(Box::new(move || {
        let _ = waker.send(Cmd::Wake);
    }));
    let flow = loop {
        match wait_or_wake(rx, inner.config.tick) {
            None | Some(Flow::Elapsed) => {}
            Some(other) => break other,
        }
        let listening = listener();
        for event in session.take_events() {
            apply_event(inner, &event, &mut attention_from_event);
            if let Some(listener) = &listening {
                listener.event(&event);
            }
        }
        // 受け手の tick は、通知で起きたときも刻みごとに1回のまま。
        if last_tick.elapsed() >= inner.config.tick {
            last_tick = Instant::now();
            if let Some(listener) = &listening {
                listener.tick();
            }
        }
        if let Some(reason) = session.closed() {
            break lost(inner, rx, format!("connection lost: {reason}"));
        }
        if Instant::now() >= next_ping {
            next_ping = Instant::now() + inner.config.ping_every;
            // A long read is being waited for (and is within its own time, which the provider's owing an answer for a call time
            // ends at the latest): no `ping` now, and none counted. A provider that handles one request at a time answers the
            // ping only after the read, so asking would make it end the connection (and the read with it). Only while no ping
            // has been missed: after one, a provider that stopped is found at the next, as it always was. So a provider that
            // stopped is found at most about 45 s after (one call time, one ping interval, one ping's wait) when a read was
            // already waiting, and about 55 s when the read came within the ping interval after; with no read, as before.
            if missed == 0 && session.busy() {
                continue;
            }
            let sent = Instant::now();
            match session.call_with("ping", &json!({}), inner.config.ping_timeout) {
                Ok(_) => missed = 0,
                Err(CallError::Closed(reason)) => {
                    break lost(inner, rx, format!("connection lost: {reason}"));
                }
                Err(e) => {
                    // The ping stood behind a long read that was already waiting when it was sent: not a miss (the read
                    // is still within its time; see above).
                    if missed == 0 && session.excused_since(Some(sent)) {
                        continue;
                    }
                    missed += 1;
                    // After a call that passed its time with nothing heard, one miss is enough (see `Session::silent`).
                    let enough = if session.silent() {
                        1
                    } else {
                        inner.config.ping_failures
                    };
                    if missed >= enough {
                        let message = format!("ping failed {missed} times: {e}");
                        session.closing_because(&message);
                        break lost(inner, rx, message);
                    }
                }
            }
        }
    };
    lock(&inner.status).last_rx_at = session.last_rx_at();
    *lock(&inner.session) = None;
    // What a call still in flight is told: why QuantsDig ends this connection (not the end of the provider's output that follows).
    session.close_because(match &flow {
        Flow::Restart(_) | Flow::Stop { .. } => {
            "the connection is ended or made again (a stop, or new settings or stage)"
        }
        Flow::Shutdown => "the Service is ending",
        Flow::Elapsed => "the connection was lost",
    });
    flow
}

/// 切れた: 再接続の待ちに入る。`Elapsed` を返せば呼び出し側が開き直す。
fn lost(inner: &Inner, rx: &Receiver<Cmd>, message: String) -> Flow {
    lock(&inner.status).failures = 1;
    set(
        inner,
        State::Reconnecting,
        Some(Reason {
            code: "CONNECTION_LOST".into(),
            message,
        }),
        false,
        true,
    );
    wait(rx, inner.config.backoff_min)
}

fn apply_event(inner: &Inner, event: &Event, attention_from_event: &mut bool) {
    match event.event.as_str() {
        "attention" if event.data.get("scope").is_none_or(Value::is_null) => {
            let text = |key: &str| {
                event
                    .data
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            };
            let flag = |key: &str| {
                event
                    .data
                    .get(key)
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            };
            let code = Some(text("reason"))
                .filter(|c| !c.is_empty())
                .unwrap_or_else(|| "ATTENTION".into());
            set(
                inner,
                State::Attention,
                Some(Reason {
                    code,
                    message: String::new(),
                }),
                flag("needs_human"),
                flag("retryable"),
            );
            *attention_from_event = true;
        }
        "session" => {
            let Some(layer) = event
                .data
                .get("layer")
                .and_then(Value::as_u64)
                .and_then(|l| u8::try_from(l).ok())
            else {
                return;
            };
            let up = event.data.get("state").and_then(Value::as_str) == Some("UP");
            let text = |key: &str| {
                event
                    .data
                    .get(key)
                    .and_then(Value::as_str)
                    .map(str::to_string)
            };
            let flag = |key: &str| {
                event
                    .data
                    .get(key)
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            };
            lock(&inner.status).layers.insert(
                layer,
                Layer {
                    up,
                    since: text("since"),
                    reason: text("reason"),
                    planned: flag("planned"),
                    needs_human: flag("needs_human"),
                },
            );
            // 人が直して、ゲートウェイ側がつながり直した: 注意の印を下ろす。
            if up && layer >= 2 && *attention_from_event {
                *attention_from_event = false;
                set(inner, State::Ready, None, false, false);
            }
        }
        _ => {}
    }
}
