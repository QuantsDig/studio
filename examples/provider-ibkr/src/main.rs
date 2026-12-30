//! IBKR(IB Gateway / TWS API)につなぐ Provider Spec 0.1 のプロバイダ(読み取り+ペーパーでの発注)。
//!
//! 仕様: docs/spec/provider.md。標準入力に1行1JSON(QRP→プロバイダ)、標準出力に1行1JSON
//! (プロバイダ→QRP)。標準エラーは人が読むログ(秘密・口座番号・相場の値は書かない)。
//!
//! 読み取り: `hello`・`spec`・`ping`・`shutdown`、`account.balance`、`account.positions`、`orders.list`、
//! `fills.list`、通知 `session`・`orders`。
//! 発注系(`orders.rs`): `x-ibkr.orders.whatif`(手数料・証拠金の事前確認)、`orders.place`(指値×当日だけ)、
//! `orders.cancel`。ペーパー口座(`DU…`)とペーパー用ポート(4002/7497)だけ。ライブは `--allow-live` が無い限り拒否する。
//!
//! この版で **しないこと**(コードに呼び出しが存在しない。tests/no_write_calls.rs が検査する):
//! 設定の変更(Gateway の「読み取り専用API」を触る呼び出しを含む)・相場の取得・全取消・OCA注文。
//!
//! 接続: Gateway のソケット(既定 127.0.0.1:4002 = ペーパー)へ ibapi(MIT)で1本つなぎっぱなしにする。
//! 切れたら ibapi が指数的に間隔を延ばして(上限30秒)再接続し続ける(`reconnect_forever`)。再接続のあと、
//! 口座を再検査し、`orders` を購読していれば未完了注文のスナップショットを流す。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, Write};
use std::process::exit;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, Once, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use ibapi::accounts::PositionUpdate;
use ibapi::client::blocking::Client;
use ibapi::orders::{Action, ExecutionFilter, ExecutionSide, Executions, OrderStatusKind, Orders};
use ibapi::subscriptions::SubscriptionItem;
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time_tz::{OffsetResult, PrimitiveDateTimeExt};

mod account_feed;
mod account_memory;
#[cfg(unix)]
mod attach;
mod orders;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const PROTOCOL: (u32, u32) = (0, 1);
const MAX_LINE: usize = 1 << 20;
const READ_TIMEOUT: Duration = Duration::from_secs(15);
/// IB Gateway のペーパー(4002)と TWS のペーパー(7497)。これ以外のポートは `--allow-live` が要る。
const PAPER_PORTS: [u16; 2] = [4002, 7497];

// ---- 設定 -----------------------------------------------------------------

struct Config {
    host: String,
    port: u16,
    client_id: i32,
    allow_live: bool,
    /// 想定する口座(`--expect-account`。口座番号そのものか、末尾4桁以上)。つながった Gateway の
    /// 口座にこれが無ければ、何も読まず何も送らずに切る(同じ機械で別の人の Gateway につながったとき)。
    expect_account: Option<String>,
    /// 初めてつながった口座を覚え、以後照合する(0.6.5)。`--expect-account` があればそちらを使う。
    memory: account_memory::AccountMemory,
    feed: account_feed::FeedSettings,
    /// 起動から、この時間までは、接続と最初の一括を待ってから応答する(それを過ぎたら待たない)。
    startup_wait: Duration,
    /// 同時に出せる未約定の注文の数(このプロバイダが守る上限)。
    max_open_orders: usize,
    /// attach(UDS)で常駐する。false なら stdio の spawn(従来どおり)。
    attach: bool,
    /// attach のソケットのパス。
    socket: Option<std::path::PathBuf>,
    /// 無通信がこの時間続いたら、attach のセッションを自分から閉じる(`limits.session_idle_s`)。
    session_idle: Duration,
}

fn parse_args(args: &[String]) -> Result<Config, String> {
    let mut host = "127.0.0.1".to_string();
    let mut port: u16 = 4002;
    let mut client_id: i32 = 100;
    let mut allow_live = false;
    let mut expect_account: Option<String> = None;
    let mut accounts_file: Option<std::path::PathBuf> = None;
    let mut feed = account_feed::FeedSettings::default();
    let mut startup_wait = Duration::from_secs(8);
    let mut max_open_orders: usize = 10;
    let mut attach = false;
    let mut socket: Option<std::path::PathBuf> = None;
    let mut session_idle = Duration::from_secs(60);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().cloned().ok_or(format!("{name} に値が要ります"));
        match arg.as_str() {
            "--host" => host = value("--host")?,
            "--port" => {
                port = value("--port")?
                    .parse()
                    .map_err(|_| "--port は数".to_string())?
            }
            "--client-id" => {
                client_id = value("--client-id")?
                    .parse()
                    .map_err(|_| "--client-id は整数".to_string())?
            }
            "--allow-live" => allow_live = true,
            "--expect-account" => {
                let v = value("--expect-account")?;
                if v.len() < 4 || !v.bytes().all(|c| c.is_ascii_alphanumeric()) {
                    return Err(
                        "--expect-account は口座番号か、その末尾4桁以上(英数字)".to_string()
                    );
                }
                expect_account = Some(v);
            }
            "--accounts-file" => {
                accounts_file = Some(std::path::PathBuf::from(value("--accounts-file")?))
            }
            "--attach" => attach = true,
            "--socket" => socket = Some(std::path::PathBuf::from(value("--socket")?)),
            "--session-idle-secs" => session_idle = secs(&value("--session-idle-secs")?)?,
            "--max-open-orders" => {
                max_open_orders = value("--max-open-orders")?
                    .parse()
                    .map_err(|_| "--max-open-orders は整数".to_string())?
            }
            "--startup-wait-secs" => startup_wait = secs(&value("--startup-wait-secs")?)?,
            "--refresh-min-secs" => feed.refresh_min = secs(&value("--refresh-min-secs")?)?,
            "--account-notify-min-secs" => {
                feed.notify_min = secs(&value("--account-notify-min-secs")?)?
            }
            "--order-debounce-secs" => {
                feed.order_debounce = secs(&value("--order-debounce-secs")?)?
            }
            other => return Err(format!("未知の引数: {other}")),
        }
    }
    if (attach || socket.is_some()) && !cfg!(unix) {
        return Err("attach(UDS)は Unix だけです".to_string());
    }
    if socket.is_some() && !attach {
        return Err("--socket は --attach と一緒に使います".to_string());
    }
    if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        return Err(format!("接続先はloopbackだけです: {host}"));
    }
    if !PAPER_PORTS.contains(&port) && !allow_live {
        return Err(format!(
            "ポート{port}はペーパー用(4002/7497)ではありません。ライブはユーザーの明示承認のあと --allow-live を付ける"
        ));
    }
    Ok(Config {
        host,
        port,
        client_id,
        allow_live,
        expect_account,
        memory: account_memory::AccountMemory::new(
            accounts_file.or_else(account_memory::AccountMemory::default_path),
        ),
        feed,
        startup_wait,
        max_open_orders,
        attach,
        socket,
        session_idle,
    })
}

fn secs(text: &str) -> Result<Duration, String> {
    text.parse::<u64>()
        .map(Duration::from_secs)
        .map_err(|_| "秒は整数".to_string())
}

// ---- エラー ---------------------------------------------------------------

#[derive(Debug)]
struct Fail {
    code: &'static str,
    message: String,
    detail: Option<Value>,
}

impl Fail {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Fail {
            code,
            message: message.into(),
            detail: None,
        }
    }

    /// 仕様 §5.1 の表。`retryable` と `needs_human` はプロバイダが必ず書く。
    fn flags(&self) -> (bool, bool) {
        match self.code {
            "NOT_READY" | "CONNECT" | "TIMEOUT" | "RATE_LIMITED" | "SESSION_BUSY" => (true, false),
            "AUTH_REQUIRED"
            | "TRADE_LOCK"
            | "TERMS_ACCEPT_REQUIRED"
            | "READ_ONLY_GATEWAY"
            | "LIVE_NOT_ALLOWED"
            | "ACCOUNT_MISMATCH" => (false, true),
            _ => (false, false),
        }
    }

    fn to_json(&self) -> Value {
        let (retryable, needs_human) = self.flags();
        let mut error = json!({
            "code": self.code, "message": self.message, "retryable": retryable, "needs_human": needs_human,
        });
        if let Some(detail) = &self.detail {
            error["detail"] = detail.clone();
        } else if self.code == "NOT_READY" {
            // 待てば解消する。いつ再試行すればよいかの目安(事実ではなく案内)。
            error["detail"] = json!({"retry_after_ms": 1000});
        }
        error
    }
}

// ---- 紙口座の注意書き(10141) -------------------------------------------------------

/// Gateway の「Paper trading disclaimer must first be accepted」。紙口座の Gateway を最初から起動した
/// 時に出る注意書き(This is not a brokerage account)が開いたままだと、API の要求はこの番号で断られる
/// (2026-12-14 朝の運用)。同意は人の操作(または IBC の
/// `AcceptNonBrokerageAccountWarning`)で、このプロバイダは押さない。
const DISCLAIMER_CODE: i32 = 10141;
/// 10141 を見てから、口座の値がまだ届いていない間 true。
static DISCLAIMER: AtomicBool = AtomicBool::new(false);
/// その間の `session` の知らせを出したか(1度だけ出す)。
static DISCLAIMER_SAID: AtomicBool = AtomicBool::new(false);

/// Gateway の通知の番号を見る。10141 なら覚える(知らせは `Shared::disclaimer_seen`)。
fn saw_code(code: i32) -> bool {
    if code == DISCLAIMER_CODE {
        DISCLAIMER.store(true, Ordering::SeqCst);
    }
    code == DISCLAIMER_CODE
}

fn disclaimer_pending() -> bool {
    DISCLAIMER.load(Ordering::SeqCst)
}

/// つながらなかった時に1度だけ、素のソケットで「つなぎ始め」(ハンドシェイクと START_API)を送り、
/// Gateway が最初に返す断りの番号を読む。紙口座の注意書きが開いたままだと、Gateway は接続の途中で
/// `id=-1, code=10141` を1通だけ返して切る(本番 2026-12-15 21:56 の実測)。
/// ibapi はこの1通を接続の失敗と一緒に捨てるので、ここで読む。送るのはつなぎ始めだけで、要求は
/// 送らない。古い(文字の)形の版で話す(v100..151: 断りは `4\0 2\0 id\0 code\0 …`)。
fn probe_refusal(host: &str, port: u16, client_id: i32) -> Option<i32> {
    use std::io::Read;
    use std::net::{TcpStream, ToSocketAddrs};
    const WAIT: Duration = Duration::from_secs(3);
    let addr = (host, port).to_socket_addrs().ok()?.next()?;
    let mut socket = TcpStream::connect_timeout(&addr, WAIT).ok()?;
    socket.set_read_timeout(Some(WAIT)).ok()?;
    socket.set_write_timeout(Some(WAIT)).ok()?;
    let read_frame = |socket: &mut TcpStream| -> Option<Vec<u8>> {
        let mut len = [0u8; 4];
        socket.read_exact(&mut len).ok()?;
        let len = u32::from_be_bytes(len) as usize;
        if len > 1 << 20 {
            return None;
        }
        let mut body = vec![0u8; len];
        socket.read_exact(&mut body).ok()?;
        Some(body)
    };
    let mut hello = b"API\0".to_vec();
    hello.extend(framed(b"v100..151"));
    socket.write_all(&hello).ok()?;
    read_frame(&mut socket)?; // 版と時刻
    socket
        .write_all(&framed(
            format!("71\x002\x00{client_id}\x00\x00").as_bytes(),
        ))
        .ok()?;
    // 断りなら最初の数通のうちに来る(つながる時は NextValidId などが先に来る)。
    for _ in 0..4 {
        let frame = read_frame(&mut socket)?;
        if let Some(code) = refusal_code(&frame) {
            return Some(code);
        }
    }
    None
}

/// 長さ(4バイト、ビッグエンディアン)を前に付ける。
fn framed(body: &[u8]) -> Vec<u8> {
    let mut out = (body.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(body);
    out
}

/// 文字の形の断り(`4\0 2\0 id\0 code\0 message\0`)なら、その番号。
fn refusal_code(frame: &[u8]) -> Option<i32> {
    let mut fields = frame.split(|b| *b == 0);
    if fields.next()? != b"4" {
        return None;
    }
    let _version = fields.next()?;
    let _id = fields.next()?;
    std::str::from_utf8(fields.next()?).ok()?.parse().ok()
}

fn disclaimer_fail() -> Fail {
    Fail::new(
        "TERMS_ACCEPT_REQUIRED",
        "IB Gateway の紙口座の注意書き(This is not a brokerage account)が、まだ同意されていません(10141)。Gateway の画面で同意するまで、API の要求は断られます",
    )
}

fn map_err(error: ibapi::Error) -> Fail {
    if let ibapi::Error::Notice(n) = &error
        && n.code == DISCLAIMER_CODE
    {
        saw_code(n.code);
        return disclaimer_fail();
    }
    if error.is_connection_lost() {
        return Fail::new("CONNECT", "Gateway との接続が切れています");
    }
    match error {
        ibapi::Error::ConnectionFailed | ibapi::Error::Shutdown => {
            Fail::new("CONNECT", "Gateway に接続できません")
        }
        other => Fail::new("INTERNAL", other.to_string()),
    }
}

// ---- 共有の状態と出力 ---------------------------------------------------------

struct Shared {
    cfg: Config,
    /// いまのセッションの書き出し先(`None` なら誰もつながっていない。通知は捨てる)。
    out: Mutex<Option<Out>>,
    /// セッションの世代(`begin_session` のたびに増える)。
    session_gen: std::sync::atomic::AtomicU64,
    /// attach で、いま誰かがセッションを持っている。
    session_busy: AtomicBool,
    /// `shutdown`(このセッションを閉じる)を受けた。
    session_close: AtomicBool,
    /// (epoch の番号, seq)。通知を書き出す間ずっと持つので、seq の順と書き出しの順が一致する。
    stream: Mutex<(u64, u64)>,
    stage: AtomicU8,
    client: RwLock<Option<Arc<Client>>>,
    stopping: AtomicBool,
    monitor_once: Once,
    /// 購読中のトピック(`session`・`attention` は購読なしで常に届く)。
    topics: Mutex<HashSet<String>>,
    /// 銘柄コード → 契約・売買単位・呼値(接続を作り直したら捨てる)。
    instruments: Mutex<HashMap<String, orders::Instrument>>,
    /// 確認から発注までを直列にする(同じ `client_id` の二重発注を防ぐ)。
    place_lock: Mutex<()>,
    started: std::time::Instant,
    /// このプロセスの識別(`hello.instance`)。プロセスごとに新しい。
    instance_id: String,
    started_at: String,
    /// 口座要約の購読で持つ口座の最新値(`account_feed.rs`)。
    feed: account_feed::Feed,
    /// 層3(Gateway と IBKR のサーバーのあいだ)。
    layer3: Mutex<Layer3>,
}

/// プロセスごとに新しい識別子(pid と起動時刻のナノ秒)。
/// セッションの書き出し先。`generation` は、古いセッションの遅れた応答を新しいセッションに混ぜないための世代。
struct Out {
    generation: u64,
    writer: Box<dyn Write + Send>,
}

thread_local! {
    /// この実行の流れが答える相手のセッションの世代(0 は、いまのセッションに通知を出す流れ)。
    static REPLY_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// 要求を別スレッドで処理する。答えは、要求を受けたセッションにだけ返す(その間に別のセッションに替わっていたら捨てる)。
fn spawn_gen<F: FnOnce() + Send + 'static>(f: F) {
    let generation = REPLY_GEN.with(|g| g.get());
    thread::spawn(move || {
        REPLY_GEN.with(|g| g.set(generation));
        f();
    });
}

fn new_instance_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("i-{:x}{:x}", std::process::id(), nanos)
}

/// 日本時間のいま(0:00 からの分、曜日 月=1〜日=7)。日本は夏時間がないので +9 時間で足りる。
fn tokyo_now() -> (u32, u8) {
    let t = OffsetDateTime::now_utc().to_offset(time::macros::offset!(+9));
    (
        t.hour() as u32 * 60 + t.minute() as u32,
        t.weekday().number_from_monday(),
    )
}

fn now_utc() -> String {
    let now = OffsetDateTime::now_utc()
        .replace_nanosecond(0)
        .unwrap_or_else(|_| OffsetDateTime::now_utc());
    now.format(&Rfc3339).unwrap_or_default()
}

impl Shared {
    /// 通知など、いまのセッションへ書く(誰もつながっていなければ捨てる)。
    fn write_line(&self, value: &Value) {
        self.write_for(0, value);
    }

    /// `generation` が 0 でなければ、その世代のセッションにだけ書く。
    fn write_for(&self, generation: u64, value: &Value) {
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(o) = out.as_mut()
            && (generation == 0 || generation == o.generation)
        {
            let _ = writeln!(o.writer, "{value}");
            let _ = o.writer.flush();
        }
    }

    fn ok(&self, id: &Value, result: Value) {
        let generation = REPLY_GEN.with(|g| g.get());
        self.write_for(generation, &json!({"id": id, "result": result}));
    }

    fn fail(&self, id: &Value, fail: Fail) {
        // 注意書きが開いたままの間の「まだ」は、待っても直らないので人の操作待ちとして返す。
        let fail = if disclaimer_pending() && matches!(fail.code, "NOT_READY" | "TIMEOUT") {
            disclaimer_fail()
        } else {
            fail
        };
        if fail.code == "TERMS_ACCEPT_REQUIRED" {
            self.disclaimer_seen();
        }
        let generation = REPLY_GEN.with(|g| g.get());
        self.write_for(generation, &json!({"id": id, "error": fail.to_json()}));
    }

    /// 新しいセッションを始める: 書き出し先を替え、段階・購読を捨て、`epoch` を新しくする(仕様 §2.3)。
    /// Gateway への接続と口座要約の購読は、セッションに関係なく続く。
    fn begin_session(&self, writer: Box<dyn Write + Send>) -> u64 {
        let generation = self.session_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.stage.store(0, Ordering::Relaxed);
        self.topics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.session_close.store(false, Ordering::Relaxed);
        self.new_epoch();
        *self.out.lock().unwrap_or_else(|e| e.into_inner()) = Some(Out { generation, writer });
        REPLY_GEN.with(|g| g.set(generation));
        generation
    }

    fn end_session(&self, generation: u64) {
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        if out.as_ref().is_some_and(|o| o.generation == generation) {
            *out = None;
        }
    }

    /// 接続と口座要約の購読の常駐スレッドを(まだなら)始める。
    fn ensure_started(self: &Arc<Self>) {
        let sh2 = self.clone();
        self.monitor_once.call_once(move || {
            let sh3 = sh2.clone();
            thread::spawn(move || monitor(sh2));
            thread::spawn(move || account_feed::run(sh3));
        });
    }

    fn epoch(&self) -> String {
        format!(
            "e{}",
            self.stream.lock().unwrap_or_else(|e| e.into_inner()).0
        )
    }

    /// 通知。`session`・`attention`・`spec.changed` は購読なしで常に届く(この版は購読するトピックが無い)。
    fn event(&self, topic: &str, data: Value) {
        let mut guard = self.stream.lock().unwrap_or_else(|e| e.into_inner());
        guard.1 += 1;
        let message = json!({"event": topic, "epoch": format!("e{}", guard.0), "seq": guard.1, "at": now_utc(), "data": data});
        self.write_line(&message);
    }

    /// 再接続やデータ欠けのあとに呼ぶ。epoch が変わり、seq は1から数え直す。
    fn new_epoch(&self) {
        let mut guard = self.stream.lock().unwrap_or_else(|e| e.into_inner());
        guard.0 += 1;
        guard.1 = 0;
        self.instruments
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    fn epoch_number(&self) -> u64 {
        self.stream.lock().unwrap_or_else(|e| e.into_inner()).0
    }

    fn subscribed(&self, topic: &str) -> bool {
        self.topics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(topic)
    }

    /// 購読者がいれば `orders` を流す。
    fn orders_event(&self, snapshot: bool, orders: Vec<Value>) {
        if self.subscribed("orders") {
            self.event("orders", json!({"snapshot": snapshot, "orders": orders}));
        }
    }

    fn session(&self, layer: u8, state: &str, reason: &str, needs_human: bool, retryable: bool) {
        self.event(
            "session",
            json!({
                "layer": layer, "state": state, "since": now_utc(), "reason": reason,
                "needs_human": needs_human, "retryable": retryable, "planned": false,
            }),
        );
    }

    fn client(&self) -> Result<Arc<Client>, Fail> {
        let client = self
            .client
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        match client {
            Some(c) if c.is_connected() => Ok(c),
            _ => Err(Fail::new(
                "NOT_READY",
                "Gateway につながっていません(再接続を待っています)",
            )),
        }
    }
}

// ---- 接続係 ---------------------------------------------------------------

fn connect(cfg: &Config) -> Result<(Client, ibapi::subscriptions::NoticeStream), ibapi::Error> {
    Client::builder()
        .address(format!("{}:{}", cfg.host, cfg.port))
        .client_id(cfg.client_id)
        .one_shot_timeout(READ_TIMEOUT)
        .reconnect_forever()
        .connect_with_notice_stream()
}

/// 口座の検査の断りのうち、人の操作を待つもの(つながり直しても変わらない: ライブ口座が見える、
/// 想定した口座が無い)。ほかの断り(口座の一覧がまだ届かない、時間切れ、切断)は、Gateway の
/// 再起動・ログインの直後に起きうるので、つなぎ直して試し続ける(0.6.6)。
fn needs_human(fail: &Fail) -> bool {
    matches!(fail.code, "LIVE_NOT_ALLOWED" | "ACCOUNT_MISMATCH")
}

/// ibapi のつなぎ直しを待つ長さ。これを過ぎても戻らなければ、接続を捨てて最初からつなぎ直す(0.6.6)。
const RECONNECT_GIVE_UP: Duration = Duration::from_secs(120);

/// 接続係の stderr の1行(時刻つき。ログから、いつ切れていつ戻ったかを読めるように。0.6.6)。
fn log_line(message: &str) {
    eprintln!("ibkr: {} {message}", now_utc());
}

/// 接続を持ち続ける。つながるまで待ち間隔を倍にして試し(上限60秒)、つながったあとは
/// `is_connected()` の変化を層2の `session` として通知する(再接続そのものは ibapi がやる)。
/// 口座の検査が人の操作を待つ断りなら止まる。それ以外の断りと、ibapi のつなぎ直しが
/// [`RECONNECT_GIVE_UP`] を過ぎても戻らないときは、接続を捨てて最初からつなぎ直す。
fn monitor(sh: Arc<Shared>) {
    let mut backoff = 1u64;
    while !sh.stopping.load(Ordering::Relaxed) {
        match connect(&sh.cfg) {
            Ok((client, notices)) => {
                let client = Arc::new(client);
                if let Err(fail) = check_paper(&client, &sh.cfg) {
                    client.disconnect();
                    log_line(&format!(
                        "口座の検査で止めました({}): {}",
                        fail.code, fail.message
                    ));
                    if needs_human(&fail) {
                        // ライブ口座・別の口座が見えている: 何も送らずに切り、人の操作を待つ(再試行しない)。
                        sh.event(
                            "attention",
                            json!({"reason": fail.code, "needs_human": true, "retryable": false, "fixable_by_user": "YES"}),
                        );
                        sh.session(2, "DOWN", fail.code, true, false);
                        return;
                    }
                    sh.session(2, "DOWN", fail.code, false, true);
                    thread::sleep(Duration::from_secs(backoff));
                    backoff = (backoff * 2).min(60);
                    continue;
                }
                backoff = 1;
                // つながった: 注意書きは同意された。
                DISCLAIMER.store(false, Ordering::SeqCst);
                DISCLAIMER_SAID.store(false, Ordering::SeqCst);
                *sh.client.write().unwrap_or_else(|e| e.into_inner()) = Some(client.clone());
                log_line(&format!(
                    "Gateway に接続(server_version={})",
                    client.server_version()
                ));
                sh.session(2, "UP", "CONNECTED", false, false);
                let sh2 = sh.clone();
                thread::spawn(move || watch_notices(sh2, notices));
                let mut up = true;
                let mut down_since = None;
                while !sh.stopping.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_secs(1));
                    let now_up = client.is_connected();
                    if now_up != up {
                        up = now_up;
                        if up {
                            down_since = None;
                            sh.new_epoch();
                            // 再接続のたびに口座を再検査する(ログインし直しで別の口座になりうる)。
                            if let Err(fail) = check_paper(&client, &sh.cfg) {
                                client.disconnect();
                                *sh.client.write().unwrap_or_else(|e| e.into_inner()) = None;
                                log_line(&format!(
                                    "つなぎ直しの口座の検査で止めました({}): {}",
                                    fail.code, fail.message
                                ));
                                if needs_human(&fail) {
                                    sh.event(
                                        "attention",
                                        json!({"reason": fail.code, "needs_human": true, "retryable": false, "fixable_by_user": "YES"}),
                                    );
                                    sh.session(2, "DOWN", fail.code, true, false);
                                    return;
                                }
                                // Gateway のログインの直後などで一覧がまだ無い: 最初からつなぎ直す。
                                sh.session(2, "DOWN", fail.code, false, true);
                                break;
                            }
                            log_line("Gateway につなぎ直しました");
                            sh.session(2, "UP", "RECONNECTED", false, false);
                            // 再同期: 切れている間に変わった未完了注文を、購読者へスナップショットで渡す。
                            if sh.subscribed("orders") {
                                match orders_list(&client, None) {
                                    Ok(v) => sh.orders_event(
                                        true,
                                        v["orders"].as_array().cloned().unwrap_or_default(),
                                    ),
                                    Err(f) => {
                                        eprintln!("ibkr: 再同期の注文取得に失敗: {}", f.message)
                                    }
                                }
                            }
                        } else {
                            down_since = Some(Instant::now());
                            log_line("Gateway との接続が切れました(つなぎ直しを待ちます)");
                            sh.session(2, "DOWN", "CONNECTION_LOST", false, true);
                        }
                    } else if !up
                        && down_since.is_some_and(|at: Instant| at.elapsed() >= RECONNECT_GIVE_UP)
                    {
                        // ibapi のつなぎ直しが戻らない: 接続を捨てて最初からつなぎ直す。
                        log_line("つなぎ直しが戻らないので、接続を作り直します");
                        client.disconnect();
                        *sh.client.write().unwrap_or_else(|e| e.into_inner()) = None;
                        break;
                    }
                }
                if sh.stopping.load(Ordering::Relaxed) {
                    return;
                }
                thread::sleep(Duration::from_secs(backoff));
                backoff = (backoff * 2).min(60);
            }
            Err(error) => {
                let (mut reason, mut needs_human) = match &error {
                    ibapi::Error::ClientIdInUse { .. } => ("CLIENT_ID_IN_USE", true),
                    ibapi::Error::ConnectionRejected(_) => ("CONNECTION_REJECTED", true),
                    _ => ("CONNECT_FAILED", false),
                };
                // 途中で切られた: 紙口座の注意書きが開いたままかを、つなぎ始めだけを送って確かめる(0.6.7)。
                if reason == "CONNECT_FAILED"
                    && probe_refusal(&sh.cfg.host, sh.cfg.port, sh.cfg.client_id)
                        == Some(DISCLAIMER_CODE)
                {
                    reason = "PAPER_DISCLAIMER_NOT_ACCEPTED";
                    needs_human = true;
                    saw_code(DISCLAIMER_CODE);
                }
                log_line(&format!("接続できません({reason}): {error}"));
                let already = reason == "PAPER_DISCLAIMER_NOT_ACCEPTED"
                    && DISCLAIMER_SAID.swap(true, Ordering::SeqCst);
                if already {
                    // 同じ知らせを毎回は出さない(層2は DOWN のまま、試し続ける)。
                    thread::sleep(Duration::from_secs(backoff));
                    backoff = (backoff * 2).min(60);
                    continue;
                }
                if needs_human {
                    sh.event(
                        "attention",
                        json!({"reason": reason, "needs_human": true, "retryable": false, "fixable_by_user": "YES"}),
                    );
                }
                sh.session(2, "DOWN", reason, needs_human, !needs_human);
                thread::sleep(Duration::from_secs(backoff));
                backoff = (backoff * 2).min(60);
            }
        }
    }
}

/// ペーパー口座(`DU…`)だけを許す。口座が空なら NOT_READY、ライブ口座が混ざれば LIVE_NOT_ALLOWED、
/// 想定した口座(`--expect-account`、無ければ初めてつながったときに覚えた口座)が無ければ
/// ACCOUNT_MISMATCH。口座番号はメッセージに書かない。
fn check_paper(client: &Client, cfg: &Config) -> Result<(), Fail> {
    let accounts = client.managed_accounts().map_err(map_err)?;
    let memory = cfg.expect_account.is_none().then_some(&cfg.memory);
    check_accounts(
        &accounts,
        cfg.allow_live,
        cfg.expect_account.as_deref(),
        memory,
    )
}

fn mismatch(accounts: &[String], what: &str) -> Fail {
    Fail::new(
        "ACCOUNT_MISMATCH",
        format!(
            "つながった Gateway に、{what}がありません(見えている口座 {}件)。別の人の Gateway の可能性があるため、何も読まず何も送りません",
            accounts.len()
        ),
    )
}

fn check_accounts(
    accounts: &[String],
    allow_live: bool,
    expect: Option<&str>,
    memory: Option<&account_memory::AccountMemory>,
) -> Result<(), Fail> {
    if accounts.is_empty() {
        return Err(Fail::new(
            "NOT_READY",
            "Gateway から口座の一覧が届いていません",
        ));
    }
    if let Some(e) = expect
        && !accounts.iter().any(|a| a == e || a.ends_with(e))
    {
        return Err(mismatch(accounts, "想定した口座(--expect-account)"));
    }
    if !allow_live && !accounts.iter().all(|a| a.starts_with("DU")) {
        let n = accounts.iter().filter(|a| !a.starts_with("DU")).count();
        return Err(Fail::new(
            "LIVE_NOT_ALLOWED",
            format!(
                "ペーパー口座(DU…)ではない口座が{n}件見えています。ライブはユーザーの明示承認のあと --allow-live を付ける"
            ),
        ));
    }
    if let Some(memory) = memory {
        use account_memory::Verdict;
        match memory.check(accounts) {
            Verdict::Known => {}
            Verdict::Remembered(kinds) => {
                for kind in kinds {
                    eprintln!(
                        "ibkr: 初めてつながった{}の口座を覚えました。以後、別の口座の Gateway には何もしません(覚え直すには {} を消して起動し直す)",
                        kind.label(),
                        memory
                            .path()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default()
                    );
                }
            }
            Verdict::Mismatch(kind) => {
                return Err(mismatch(
                    accounts,
                    &format!(
                        "前に覚えた{}の口座(覚え直すには {} を消して起動し直す)",
                        kind.label(),
                        memory
                            .path()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default()
                    ),
                ));
            }
            Verdict::Off(why) => {
                static ONCE: Once = Once::new();
                ONCE.call_once(|| eprintln!("ibkr: 口座の照合をしていません: {why}"));
            }
        }
    }
    Ok(())
}

/// 層3(Gateway と IBKR のサーバーのあいだ)の状態。切れた知らせのあと、戻った知らせを取り逃しても
/// 表示が残り続けないように、戻ったしるしを3通りで拾う。
/// - 1101・1102(戻った。1101 はデータが欠けた)
/// - データファームの「OK」(2104・2106・2158)。切れているときだけ戻ったしるしにする
/// - 切れたあとに、切れる前からの購読で口座の値が届いた(サーバーから値が来ている)
#[derive(Default)]
struct Layer3 {
    /// 切れていれば (切れた時刻, 通知の since, 理由)。
    down: Option<(std::time::Instant, String, &'static str)>,
}

/// 層3の変化。`new_epoch` は、切れている間の通知が欠けたので epoch を新しくする(1101)。
#[derive(Debug, PartialEq)]
struct Layer3Change {
    up: bool,
    reason: &'static str,
    new_epoch: bool,
}

impl Layer3 {
    /// Gateway の通知の番号から。1100=切れた、2110=TWS と IBKR の間が切れた。
    fn notice(&mut self, code: i32, now: std::time::Instant, since: &str) -> Option<Layer3Change> {
        let change = |up, reason, new_epoch| Layer3Change {
            up,
            reason,
            new_epoch,
        };
        match code {
            1100 | 2110 => {
                if self.down.is_some() {
                    return None; // 切れたままの重ねての知らせ
                }
                self.down = Some((now, since.to_string(), "IB_CONNECTIVITY_LOST"));
                Some(change(false, "IB_CONNECTIVITY_LOST", false))
            }
            1101 => {
                self.down = None;
                Some(change(true, "IB_CONNECTIVITY_RESTORED_DATA_LOST", true))
            }
            1102 => {
                self.down = None;
                Some(change(true, "IB_CONNECTIVITY_RESTORED", false))
            }
            // 市場データ・過去データ・銘柄定義のファームが OK。接続の初めにも来るので、切れているときだけ使う。
            2104 | 2106 | 2158 if self.down.is_some() => {
                self.down = None;
                Some(change(true, "IB_FARM_CONNECTION_OK", false))
            }
            _ => None,
        }
    }

    /// 口座の値が届いた。`subscribed_at` はその購読を始めた時刻。切れる前からの購読に値が来たなら、
    /// サーバーから値が流れている(購読し直した直後の値は Gateway の手持ちかもしれないので使わない)。
    fn data(&mut self, subscribed_at: std::time::Instant) -> Option<Layer3Change> {
        match &self.down {
            Some((at, _, _)) if subscribed_at < *at => {
                self.down = None;
                Some(Layer3Change {
                    up: true,
                    reason: "IB_DATA_RECEIVED",
                    new_epoch: false,
                })
            }
            _ => None,
        }
    }
}

impl Shared {
    fn apply_layer3(&self, change: Option<Layer3Change>) {
        let Some(change) = change else { return };
        if change.new_epoch {
            self.new_epoch();
        }
        if change.up {
            eprintln!("ibkr: 層3 UP({})", change.reason);
            self.session(3, "UP", change.reason, false, false);
        } else {
            eprintln!("ibkr: 層3 DOWN({})", change.reason);
            self.session(3, "DOWN", change.reason, false, true);
        }
    }

    /// 10141 を見た: 層2(プロバイダ↔Gateway)を人の操作待ちで DOWN にする(同意されるまでに1度)。
    fn disclaimer_seen(&self) {
        if !disclaimer_pending() || DISCLAIMER_SAID.swap(true, Ordering::SeqCst) {
            return;
        }
        eprintln!(
            "ibkr: 紙口座の注意書きが未同意です(10141)。Gateway の画面で同意するまで API は断られます"
        );
        self.session(2, "DOWN", "PAPER_DISCLAIMER_NOT_ACCEPTED", true, false);
    }

    /// 口座要約の購読から: 値が届いた。
    fn layer3_data(&self, subscribed_at: std::time::Instant) {
        if DISCLAIMER.swap(false, Ordering::SeqCst) {
            DISCLAIMER_SAID.store(false, Ordering::SeqCst);
            eprintln!("ibkr: 紙口座の注意書きは同意されました(口座の値が届いた)");
            self.session(2, "UP", "PAPER_DISCLAIMER_ACCEPTED", false, false);
        }
        let change = self
            .layer3
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .data(subscribed_at);
        self.apply_layer3(change);
    }

    /// 新しいセッションへ、層3が切れたままならそれを知らせる(QRP はセッションごとに層の表示を作り直す)。
    fn replay_layer3(&self) {
        let down = self
            .layer3
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .down
            .as_ref()
            .map(|(_, since, reason)| (since.clone(), *reason));
        if disclaimer_pending() {
            self.session(2, "DOWN", "PAPER_DISCLAIMER_NOT_ACCEPTED", true, false);
        }
        if let Some((since, reason)) = down {
            self.event(
                "session",
                json!({
                    "layer": 3, "state": "DOWN", "since": since, "reason": reason,
                    "needs_human": false, "retryable": true, "planned": false,
                }),
            );
        }
    }
}

/// Gateway が流す通知から、層3(Gateway と IBKR のあいだ)の切れ目と戻りを拾う(`Layer3`)。
/// 1300=ソケットのポートが変わった(層2)。
fn watch_notices(sh: Arc<Shared>, notices: ibapi::subscriptions::NoticeStream) {
    while let Some(notice) = notices.next() {
        // 接続の状態にかかわる番号は、後で確かめられるように残す(口座番号は含まない通知)。
        if (1100..=1300).contains(&notice.code) || (2100..=2200).contains(&notice.code) {
            eprintln!("ibkr: 通知 {}: {}", notice.code, notice.message);
        }
        if saw_code(notice.code) {
            sh.disclaimer_seen();
            continue;
        }
        if notice.code == 1300 {
            sh.session(2, "DOWN", "SOCKET_PORT_RESET", false, true);
            continue;
        }
        let change = sh.layer3.lock().unwrap_or_else(|e| e.into_inner()).notice(
            notice.code,
            std::time::Instant::now(),
            &now_utc(),
        );
        sh.apply_layer3(change);
    }
}

// ---- 値の変換 -------------------------------------------------------------

/// f64 → 10進の文字列(指数表記にしない。整数値は小数点なし)。
fn dec(x: f64) -> Option<String> {
    x.is_finite().then(|| format!("{x}"))
}

fn market_of(currency: &str) -> String {
    match currency {
        "JPY" => "JP".to_string(),
        "USD" => "US".to_string(),
        other => other.to_string(),
    }
}

fn instrument(contract: &ibapi::contracts::Contract) -> Value {
    json!({
        "market": market_of(&contract.currency.to_string()),
        "symbol": contract.symbol.to_string(),
        "x-sec_type": contract.security_type.to_string(),
        "x-exchange": contract.exchange.to_string(),
        "x-con_id": contract.contract_id,
    })
}

fn side_of(action: &Action) -> &'static str {
    match action {
        Action::Buy => "BUY",
        _ => "SELL",
    }
}

/// IBKR の状態 → 仕様の `state`(§4.3)。`Inactive` は「拒否または取消」で区別できないので REJECTED にして理由を添える。
fn state_of(
    status: &OrderStatusKind,
    filled: f64,
    remaining: f64,
) -> (&'static str, Option<String>) {
    match status {
        OrderStatusKind::ApiPending
        | OrderStatusKind::PendingSubmit
        | OrderStatusKind::PendingCancel
        | OrderStatusKind::PreSubmitted
        | OrderStatusKind::Submitted => {
            if filled > 0.0 && remaining > 0.0 {
                ("PARTIALLY_FILLED", None)
            } else {
                ("PENDING", None)
            }
        }
        OrderStatusKind::Filled => ("FILLED", None),
        OrderStatusKind::Cancelled | OrderStatusKind::ApiCancelled => ("CANCELLED", None),
        OrderStatusKind::Inactive => (
            "REJECTED",
            Some("INACTIVE(IBKR: 拒否または取消)".to_string()),
        ),
        OrderStatusKind::Unknown(raw) => ("UNKNOWN", Some(format!("IBKR status: {raw}"))),
    }
}

/// TWS の約定時刻(`20261119  09:00:01` に、`Asia/Tokyo` のような zone 名が付くことがある)を UTC の RFC 3339 へ。
/// 読めなければ None(`x-time_raw` に生の文字列を残す)。実機の約定でまだ確かめていない【未確認】。
fn parse_exec_time(raw: &str, fallback: Option<&'static time_tz::Tz>) -> Option<String> {
    let parts: Vec<&str> = raw.split_whitespace().collect();
    if parts.len() < 2 {
        return None;
    }
    let format = time::macros::format_description!("[year][month][day] [hour]:[minute]:[second]");
    let local =
        time::PrimitiveDateTime::parse(&format!("{} {}", parts[0], parts[1]), &format).ok()?;
    let zone = match parts.get(2) {
        Some(name) => time_tz::timezones::get_by_name(name)?,
        None => fallback?,
    };
    let at = match local.assume_timezone(zone) {
        OffsetResult::Some(t) | OffsetResult::Ambiguous(t, _) => t,
        OffsetResult::None => return None,
    };
    at.to_offset(time::UtcOffset::UTC)
        .replace_nanosecond(0)
        .ok()?
        .format(&Rfc3339)
        .ok()
}

// ---- 問い合わせ -----------------------------------------------------------

/// 購読を締め切りまで読む。`$f` が true を返したら(終端の印)止める。
/// (`Subscription<T>` の境界の型が ibapi の非公開の領域にあるので、関数でなくマクロで書く。)
macro_rules! drain {
    ($sub:expr, $f:expr) => {{
        let sub = &$sub;
        let mut f = $f;
        let deadline = Instant::now() + READ_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match sub.next_timeout(remaining) {
                Some(Ok(SubscriptionItem::Data(item))) => {
                    if f(item) {
                        break Ok::<(), Fail>(());
                    }
                }
                Some(Ok(SubscriptionItem::Notice(n))) => {
                    saw_code(n.code);
                }
                Some(Err(error)) => break Err(map_err(error)),
                None if sub.is_terminated() => break Ok(()),
                None => break Err(Fail::new("TIMEOUT", "Gateway からの応答がありません")),
            }
        }
    }};
}

fn pick_account(client: &Client, wanted: Option<&str>) -> Result<String, Fail> {
    let accounts = client.handshake_managed_accounts();
    match (wanted, accounts.len()) {
        (_, 0) => Err(Fail::new(
            "NOT_READY",
            "Gateway から口座の一覧が届いていません",
        )),
        (Some(a), _) if accounts.iter().any(|x| x == a) => Ok(a.to_string()),
        (Some(_), _) => Err(Fail::new(
            "INVALID_PARAMS",
            "その口座はこの接続の管理下にありません",
        )),
        (None, 1) => Ok(accounts[0].clone()),
        (None, _) => Err(Fail::new(
            "ACCOUNT_AMBIGUOUS",
            "口座が複数あります。account を指定してください",
        )),
    }
}

/// 見える口座の一覧(仕様 §4.2)。`env` はプロバイダが宣言する事実: 口座IDが `DU` で始まるものは PAPER
/// (根拠は `spec` の `features.accounts.list.note`)、ほかは UNKNOWN(実口座と決めつけない)。
/// 取れない欄は省き、理由を `unavailable` に添える。
fn accounts_list(sh: &Shared, client: &Client) -> Value {
    let accounts: Vec<Value> = client
        .handshake_managed_accounts()
        .iter()
        .map(|a| {
            let mut row = serde_json::Map::new();
            row.insert("account".into(), json!(a));
            row.insert(
                "env".into(),
                json!(if a.starts_with("DU") {
                    "PAPER"
                } else {
                    "UNKNOWN"
                }),
            );
            // 管理口座が1つのとき、口座IDが取れている(複数のときも IBKR は口座IDを返す)。
            row.insert("identified".into(), json!(true));
            match sh.feed.account_info(a) {
                Some((currencies, base)) => {
                    row.insert("currencies".into(), json!(currencies));
                    row.insert("base_currency".into(), json!(base));
                }
                None => {
                    row.insert(
                        "unavailable".into(),
                        json!({"currencies": "NOT_READY", "base_currency": "NOT_READY"}),
                    );
                }
            }
            Value::Object(row)
        })
        .collect();
    json!({"accounts": accounts, "as_of": now_utc()})
}

fn account_positions(client: &Client, account: &str) -> Result<Value, Fail> {
    let sub = client.positions().map_err(map_err)?;
    let mut positions = Vec::new();
    let result = drain!(sub, |item| match item {
        PositionUpdate::Position(p) => {
            if p.account == account
                && p.position != 0.0
                && let Some(quantity) = dec(p.position)
            {
                let mut row = Map::new();
                row.insert("instrument".into(), instrument(&p.contract));
                row.insert("quantity".into(), json!(quantity));
                // 平均取得単価。株式以外(先物など)は乗数込みの値なので出さない。
                if p.contract.security_type.to_string() == "STK"
                    && let Some(avg) = dec(p.average_cost)
                {
                    row.insert("avg_price".into(), json!(avg));
                }
                row.insert("currency".into(), json!(p.contract.currency.to_string()));
                positions.push(Value::Object(row));
            }
            false
        }
        PositionUpdate::PositionEnd => true,
    });
    sub.cancel();
    result?;
    Ok(json!({"positions": positions, "as_of": now_utc()}))
}

struct OrderRow {
    value: Map<String, Value>,
}

/// 約定数量を、読めた時だけ返す。
/// - 注文の状態の知らせ(`OrderStatus`)がある時は、その `filled`。
/// - 無い時は、注文の欄 `filled_quantity`。ただし、この欄は TWS が送らないと 0 になる(送られない=0 と区別
///   できない)ので、完了した注文の一覧(TWS が数量を送る)か、0 より大きい時だけ信じる。有効な注文の一覧で
///   知らせが無く 0 の時は、約定していないのか読めていないのか分からない(None)。
fn filled_of(status_filled: Option<f64>, field: f64, done: bool) -> Option<f64> {
    let value = match status_filled {
        Some(f) => f,
        None if done || field > 0.0 => field,
        None => return None,
    };
    value.is_finite().then_some(value)
}

/// 出した数量。完了した注文の一覧(知らせが無い)で、約定数量が読めた時だけ、残り+約定にする。
fn ordered_of(total_quantity: f64, filled_read: Option<f64>, left_unfilled_reported: bool) -> f64 {
    match filled_read {
        Some(filled) if left_unfilled_reported => total_quantity + filled,
        _ => total_quantity,
    }
}

fn order_record(
    data: &ibapi::orders::OrderData,
    status: Option<&ibapi::orders::OrderStatus>,
    done: bool,
) -> OrderRow {
    let order = &data.order;
    let filled_read = filled_of(status.map(|s| s.filled), order.filled_quantity, done);
    // 状態の判定には、読めなかった時も 0 を使う(書く値ではない)。
    let filled = filled_read.unwrap_or(0.0);
    let remaining = match status {
        Some(s) => s.remaining,
        None => (order.total_quantity - filled).max(0.0),
    };
    // 完了した注文の一覧では、TWS は「出した数量」でなく「まだ約定していない数量」を total_quantity に入れる
    // (ibapi 5.7.0 の文書: 出した数量 = total_quantity + filled_quantity)。
    let ordered = ordered_of(order.total_quantity, filled_read, done && status.is_none());
    let kind = match order.order_type.as_str() {
        "MKT" => "MARKET".to_string(),
        "LMT" => "LIMIT".to_string(),
        other => other.to_string(),
    };
    let (state, reason) = state_of(&data.order_state.status, filled, remaining);
    let mut v = Map::new();
    v.insert(
        "client_id".into(),
        if order.order_ref.is_empty() {
            Value::Null
        } else {
            json!(order.order_ref)
        },
    );
    let broker_id = if order.perm_id > 0 {
        order.perm_id.to_string()
    } else {
        data.order_id.to_string()
    };
    v.insert("broker_order_id".into(), json!(broker_id));
    v.insert("instrument".into(), instrument(&data.contract));
    v.insert("side".into(), json!(side_of(&order.action)));
    v.insert("quantity".into(), json!(dec(ordered).unwrap_or_default()));
    let session = if order.tif.as_str() == "OPG" {
        "OPEN"
    } else {
        "REGULAR"
    };
    v.insert(
        "order_type".into(),
        json!({"kind": kind, "session": session, "valid": order.tif.as_str(), "x-limit_price": order.limit_price.and_then(dec)}),
    );
    v.insert("state".into(), json!(state));
    // 約定数量が読めない時は 0 と書かない(0 は「約定していない」と読まれる)。欄なし+印にする。
    match filled_read.and_then(dec) {
        Some(f) => {
            v.insert("filled_quantity".into(), json!(f));
        }
        None => {
            v.insert("x-filled_quantity_unknown".into(), json!(true));
        }
    }
    if let Some(avg) = status
        .and_then(|s| s.average_fill_price)
        .filter(|p| *p > 0.0)
        .and_then(dec)
    {
        v.insert("avg_price".into(), json!(avg));
    }
    if let Some(reason) = reason {
        v.insert("reason".into(), json!(reason));
    }
    v.insert("updated_at".into(), json!(now_utc()));
    v.insert("x-perm_id".into(), json!(order.perm_id));
    v.insert("x-completed".into(), json!(done));
    OrderRow { value: v }
}

fn orders_list(client: &Client, wanted: Option<&str>) -> Result<Value, Fail> {
    let mut by_key: BTreeMap<String, OrderRow> = BTreeMap::new();
    for completed in [false, true] {
        let sub = if completed {
            client.completed_orders(false)
        } else {
            client.all_open_orders()
        }
        .map_err(map_err)?;
        let mut data: Vec<ibapi::orders::OrderData> = Vec::new();
        let mut statuses: BTreeMap<i32, ibapi::orders::OrderStatus> = BTreeMap::new();
        let result = drain!(sub, |item| {
            match item {
                Orders::OrderData(d) => data.push(d),
                Orders::OrderStatus(s) => {
                    statuses.insert(s.order_id, s);
                }
            }
            false
        });
        sub.cancel();
        result?;
        for d in &data {
            let row = order_record(d, statuses.get(&d.order_id), completed);
            // 同じ注文が open と completed の両方に出ることがある。perm_id(無ければ order_id)で1つにする。
            let key = if d.order.perm_id > 0 {
                format!("p{}", d.order.perm_id)
            } else {
                format!("o{}", d.order_id)
            };
            by_key.entry(key).or_insert(row);
        }
    }
    let orders: Vec<Value> = by_key
        .into_values()
        .map(|r| Value::Object(r.value))
        .filter(|v| wanted.is_none_or(|w| v["client_id"].as_str() == Some(w)))
        .collect();
    Ok(json!({"orders": orders, "as_of": now_utc()}))
}

fn fills_list(client: &Client) -> Result<Value, Fail> {
    let sub = client
        .executions(ExecutionFilter::default())
        .map_err(map_err)?;
    let mut execs: Vec<ibapi::orders::ExecutionData> = Vec::new();
    let mut commissions: BTreeMap<String, ibapi::orders::CommissionReport> = BTreeMap::new();
    let result = drain!(sub, |item| {
        match item {
            Executions::ExecutionData(e) => execs.push(e),
            Executions::CommissionReport(c) => {
                commissions.insert(c.execution_id.clone(), c);
            }
        }
        false
    });
    sub.cancel();
    result?;
    let fills: Vec<Value> = execs
        .iter()
        .map(|e| {
            let x = &e.execution;
            let mut v = Map::new();
            v.insert("fill_id".into(), json!(x.execution_id));
            v.insert(
                "broker_order_id".into(),
                json!(if x.perm_id > 0 {
                    x.perm_id.to_string()
                } else {
                    x.order_id.to_string()
                }),
            );
            if !x.order_reference.is_empty() {
                v.insert("client_id".into(), json!(x.order_reference));
            }
            v.insert("instrument".into(), instrument(&e.contract));
            v.insert(
                "side".into(),
                json!(if x.side == ExecutionSide::Bought {
                    "BUY"
                } else {
                    "SELL"
                }),
            );
            v.insert("quantity".into(), json!(dec(x.shares).unwrap_or_default()));
            v.insert("price".into(), json!(dec(x.price).unwrap_or_default()));
            if let Some((report, fee)) = commissions
                .get(&x.execution_id)
                .and_then(|r| dec(r.commission).map(|f| (r, f)))
            {
                v.insert("fee".into(), json!(fee));
                // 仕様の fee は通貨を持たないので、拡張で添える(手数料の報告が届いていない約定には fee が無い)。
                if !report.currency.is_empty() {
                    v.insert("x-fee_currency".into(), json!(report.currency));
                }
            }
            v.insert(
                "at".into(),
                parse_exec_time(&x.time, client.time_zone()).map_or(Value::Null, Value::from),
            );
            v.insert("x-time_raw".into(), json!(x.time));
            // 約定した場所(TSEJ=東証、JPNNEXT=PTS など)。台帳の点検用(0.6.3)。
            if !x.exchange.is_empty() {
                v.insert("x-venue".into(), json!(x.exchange));
            }
            Value::Object(v)
        })
        .collect();
    Ok(json!({"fills": fills, "next_cursor": Value::Null}))
}

// ---- 宣言 -----------------------------------------------------------------

fn spec(session_idle_s: u64) -> Value {
    let unsupported = json!({"access": "DENIED", "reason": "NOT_SUPPORTED", "fixable_by_user": "NO",
        "x-note": "この版のプロバイダが相場を実装していない(口座の権限の話ではない)"});
    json!({
        "provider": {"name": "ibkr", "version": VERSION},
        "protocol": {"min": "0.1", "max": "0.1"},
        "kind": "external",
        "execution": "API",
        "connection": {
            "always_on": true,
            "planned_cuts": [],
            "reauth": {"every": "weekly", "human": true},
            "x-note": "Gateway の日次再起動の時刻は Gateway の設定で、この宣言は持たない。週次の再認証は IBKR の説明に基づく理解で、手元の Gateway では未確認"
        },
        "limits": {"subscribe_lines": 0, "rate_limit": "50/s",
            "open_orders": 10, "session_idle_s": session_idle_s, "events_per_s": 50,
            "x-note": "open_orders はこのプロバイダが守る上限(--max-open-orders、既定10。IBKR が公表する値ではない)。session_idle_s は attach のセッションにだけ効く(stdio の spawn は閉じない)。events_per_s は上限の宣言で、通知は account が既定10秒に1回など、これよりずっと少ない"},
        "features": {
            "account.balance": {"fields": ["cash", "buying_power", "net_liquidation"], "source": "auto",
                "x-refresh": "任意の refresh:true は、最後の取り直しから --refresh-min-secs(既定5秒)を過ぎていれば会社の値を受け取り直す。内側なら as_of 不変でメモリの値を返す",
                "x-source": "push"},
            "accounts.list": {
                "note": "env: 口座IDが DU で始まるものを PAPER と宣言する(IBKR のペーパー口座の番号体系という理解で、手元のペーパー口座で DU を確認した)。それ以外は UNKNOWN(実口座と宣言しない)。currencies・base_currency は口座要約の購読が最初の一括を終えたあとに取れる(それまでは unavailable)"
            },
            "account.positions": {"source": "auto"},
            "orders.list": {},
            "fills.list": {"cursor": "none"},
            "orders.cancel": {},
            "orders.place": {
                "order_types": [
                    {"kind": "LIMIT", "session": "REGULAR", "valid": ["DAY"], "venue": "EXCHANGE", "rules": "IB_FIXED"},
                    {"kind": "MARKET", "session": "OPEN", "valid": ["DAY"], "venue": "EXCHANGE", "rules": "IB_FIXED",
                     "x-note": "寄付き前(日本時間 8:00〜8:19)に出す成行・当日(MKT DAY)。東証の板寄せで約定する(ペーパー口座で 2026-11-25 に確認)。OPG 指定は東証で IBKR が拒否するので使わない。注文の記録の session は IBKR の tif(DAY)から REGULAR と出る"}
                ],
                "amend": false, "idempotency": "order_ref", "odd_lot": false, "partial_fills": true,
                "cutoffs": {"MARKET_OPEN": {"time": "08:20", "tz": "Asia/Tokyo", "kind": "BROKER_DEADLINE",
                    "x-note": "このプロバイダの締め切り。8:20 以降と 8:00 前、土日の寄付きの成行は CUTOFF で拒否する(8:20 から PTS が開き、成行が板寄せより先にそこで約定しうるため)。祝日は見ない"}},
                "x-note": "売買単位(min_unit)は銘柄ごとに IBKR の contractDetails(minSize/sizeIncrement)から引く。指値の価格が呼値に合わなければ、動かさずに ORDER_NOT_ALLOWED で断る(最も近い呼値の価格を断りの文に書く)。ペーパー口座(DU…)だけ"
            },
            "x-ibkr.orders.whatif": {},
            "events": {"topics": ["session", "orders", "account"]}
        },
        "markets": {
            "JP": {"market.snapshot": unsupported, "market.history": unsupported, "market.subscribe": unsupported,
                   "orders.place": {"access": "UNTESTED", "min_unit": 100,
                       "x-min_unit": "東証の株の売買単位。銘柄ごとの単位(ETFの10など)は発注のときに IBKR の contractDetails で確かめ、合わなければ ORDER_NOT_ALLOWED で拒否する",
                       "x-note": "ペーパー口座(DU…)の東証で、寄付き前の MKT DAY が 09:00:00 の板寄せで約定した(2026-11-25、100株、確かめたのは道具からで、このプロバイダ経由は未確認)。ライブ口座は未確認で、このプロバイダは拒否する"}},
            "US": {"market.snapshot": unsupported, "market.history": unsupported, "market.subscribe": unsupported}
        },
        "rules": {"ruleset": "IB_FIXED"},
        "terms": {
            "compute_ok": "UNKNOWN",
            "storable": "UNKNOWN",
            "retention_days": "UNKNOWN",
            "derived_storable": {"aggregate_bars": "UNKNOWN", "statistics": "UNKNOWN"},
            "delete_on_cancel": "UNKNOWN",
            "redistribute": "NO",
            "ai_use": {"value": "CONDITIONAL", "conditions": [
                "自分のIBKR口座に関連する分析の目的(ユーザー判断 2026-11-19。IBKRへの確認は未了)",
                "本人以外に表示・配布しない"
            ]},
            "x-scope": "市場データ(この版は相場を取得しない)。口座情報(残高・保有・注文・約定)が「データ」に含まれるかは主契約の定義次第で未確認",
            "source": [{
                "clause": "GFIS加入者契約に関する市場データAPI補足(日本語訳。第三者への表示・配布・派生物の提供の禁止、取引関連の目的のみ)",
                "document": "IBKR 口座管理画面の契約書(ユーザーが貼付)",
                "version": "不明",
                "read_on": "2026-11-19",
                "read_by": "ユーザーと Claude",
                "level": "SUMMARY",
                "basis": "READER_INFERENCE",
                "note": "英語原本と主契約「GFIS加入者契約」は未読。保存・解約時の削除・AI入力の扱いは未確認"
            }]
        }
    })
}

// ---- メソッド -------------------------------------------------------------

fn parse_version(text: &str) -> Option<(u32, u32)> {
    let (major, minor) = text.split_once('.')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

fn need_stage(sh: &Shared, stage: u8) -> Result<(), Fail> {
    if sh.stage.load(Ordering::Relaxed) < stage {
        return Err(Fail::new(
            "STAGE_TOO_LOW",
            format!("この接続は段階{stage}未満では呼べません"),
        ));
    }
    Ok(())
}

fn hello(sh: &Arc<Shared>, id: &Value, params: &Value) {
    let asked = &params["protocol"];
    let (Some(low), Some(high)) = (
        asked["min"].as_str().and_then(parse_version),
        asked["max"].as_str().and_then(parse_version),
    ) else {
        return sh.fail(id, Fail::new("INVALID_PARAMS", "protocol は {min, max}"));
    };
    if !(low <= PROTOCOL && PROTOCOL <= high) {
        let mut fail = Fail::new("PROTOCOL_MISMATCH", "話せる版の範囲が重なりません");
        fail.detail = Some(json!({"provider": {"min": "0.1", "max": "0.1"}}));
        return sh.fail(id, fail);
    }
    let stage = params["stage"].as_u64().unwrap_or(0).min(4) as u8;
    sh.stage.store(stage, Ordering::Relaxed);
    sh.ok(
        id,
        json!({"protocol": "0.1", "provider": {"name": "ibkr", "version": VERSION}, "epoch": sh.epoch(),
               "instance": {"id": sh.instance_id, "started_at": sh.started_at}, "now": now_utc()}),
    );
    // hello の応答のあとで接続を始める(通知が応答より先に出ないように)。attach では起動時に始めてある。
    sh.ensure_started();
    // すでにつながっているなら(attach で常駐していたとき)、このセッションの最初の通知として知らせる。
    if sh.client().is_ok() {
        sh.session(2, "UP", "CONNECTED", false, false);
    }
    sh.replay_layer3();
}

fn handle(sh: &Arc<Shared>, message: Value) {
    let id = message.get("id").cloned().unwrap_or(Value::Null);
    let (Some(method), params) = (
        message["method"].as_str().map(str::to_string),
        message["params"].clone(),
    ) else {
        return sh.fail(&id, Fail::new("INVALID_PARAMS", "method は文字列"));
    };
    let params = if params.is_null() { json!({}) } else { params };
    if !params.is_object() {
        return sh.fail(&id, Fail::new("INVALID_PARAMS", "params はオブジェクト"));
    }
    match method.as_str() {
        "hello" => hello(sh, &id, &params),
        "spec" => sh.ok(&id, spec(sh.cfg.session_idle.as_secs())),
        "ping" => sh.ok(&id, json!({"at": now_utc()})),
        "shutdown" => {
            sh.ok(&id, json!({}));
            if sh.cfg.attach {
                // attach: 「このセッションを閉じる」だけで、プロバイダは終わらない(仕様 §2.1)。
                sh.session_close.store(true, Ordering::Relaxed);
            } else {
                sh.stopping.store(true, Ordering::Relaxed);
                exit(0);
            }
        }
        "orders.place" | "orders.cancel" => {
            if sh.stage.load(Ordering::Relaxed) < 2 {
                return sh.fail(
                    &id,
                    Fail::new("READ_ONLY_STAGE", "この接続は読み取りの段階です"),
                );
            }
            spawn_method(sh, id, method, params);
        }
        "x-ibkr.orders.whatif" => {
            if let Err(fail) = need_stage(sh, 1) {
                return sh.fail(&id, fail);
            }
            spawn_method(sh, id, method, params);
        }
        "subscribe" => {
            let mut granted = Vec::new();
            let mut denied = Vec::new();
            for entry in params["topics"].as_array().cloned().unwrap_or_default() {
                match entry["topic"].as_str() {
                    Some(t @ ("session" | "attention" | "spec.changed")) => {
                        granted.push(t.to_string())
                    }
                    Some(t @ ("orders" | "account")) => {
                        sh.topics
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(t.to_string());
                        granted.push(t.to_string());
                    }
                    other => denied.push(json!({"topic": other, "reason": "NOT_SUPPORTED"})),
                }
            }
            sh.ok(&id, json!({"granted": granted, "denied": denied}))
        }
        "unsubscribe" => {
            for entry in params["topics"].as_array().cloned().unwrap_or_default() {
                if let Some(t) = entry["topic"].as_str() {
                    sh.topics
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(t);
                }
            }
            sh.ok(&id, json!({}))
        }
        "account.balance" | "accounts.list" | "account.positions" | "orders.list"
        | "fills.list" => {
            if let Err(fail) = need_stage(sh, 1) {
                return sh.fail(&id, fail);
            }
            // IBKR への問い合わせは待たされることがあるので、要求ごとに別スレッドで答える(ping を止めない)。
            let sh = sh.clone();
            spawn_gen(move || {
                let result = read_method(&sh, &method, &params);
                match result {
                    Ok(v) => sh.ok(&id, v),
                    Err(f) => sh.fail(&id, f),
                }
            });
        }
        other => sh.fail(
            &id,
            Fail::new("METHOD_NOT_FOUND", format!("未知のメソッド: {other}")),
        ),
    }
}

/// IBKR への問い合わせは待たされることがあるので、要求ごとに別スレッドで答える(ping を止めない)。
fn spawn_method(sh: &Arc<Shared>, id: Value, method: String, params: Value) {
    let sh = sh.clone();
    spawn_gen(move || {
        let result = write_method(&sh, &method, &params);
        match result {
            Ok(v) => sh.ok(&id, v),
            Err(f) => sh.fail(&id, f),
        }
    });
}

/// 発注系。接続のたびに口座がペーパーであることを確かめてから動く。
fn write_method(sh: &Shared, method: &str, params: &Value) -> Result<Value, Fail> {
    startup_wait(sh, false);
    let client = sh.client()?;
    check_paper(&client, &sh.cfg)?;
    let account = pick_account(&client, params["account"].as_str())?;
    match method {
        "orders.cancel" => {
            let client_id = params["client_id"]
                .as_str()
                .filter(|c| !c.is_empty())
                .ok_or_else(|| Fail::new("INVALID_PARAMS", "client_id が要ります"))?;
            let _lock = sh.place_lock.lock().unwrap_or_else(|e| e.into_inner());
            let record = orders::cancel(&client, client_id)?;
            sh.feed.mark_dirty();
            sh.orders_event(false, vec![record.clone()]);
            Ok(record)
        }
        "orders.place" | "x-ibkr.orders.whatif" => {
            let is_place = method == "orders.place";
            let req = orders::parse_request(params, account, is_place)?;
            let inst = orders::resolve(&client, &sh.instruments, &req.symbol)?;
            orders::check_quantity(&inst, req.quantity)?;
            let price = match req.limit_price {
                // 呼値に合わない価格は、丸めて出さずに断る(利用者の入れた値は動かさない)。
                Some(lp) => Some(orders::require_tick(&inst.ticks, lp)?),
                None => {
                    // 寄付きの成行: 寄付き前だけ出す(what-if は時刻を問わない)。
                    if is_place {
                        let (min, wd) = tokyo_now();
                        orders::check_open_window(min, wd)?;
                    }
                    None
                }
            };
            if is_place {
                let _lock = sh.place_lock.lock().unwrap_or_else(|e| e.into_inner());
                let record = orders::place(&client, &inst, &req, price, sh.cfg.max_open_orders)?;
                sh.feed.mark_dirty();
                sh.orders_event(false, vec![record.clone()]);
                Ok(record)
            } else {
                orders::dry_run(&client, &inst, &req, price)
            }
        }
        _ => Err(Fail::new("METHOD_NOT_FOUND", method.to_string())),
    }
}

/// 起動直後だけ、接続(と、残高なら最初の一括)を短く待つ。`hello` は待たせず、待つのは各メソッドの側。
/// 猶予(`--startup-wait-secs`)を過ぎたら待たず、つながっていなければ `NOT_READY` を返す。
fn startup_wait(sh: &Shared, need_feed: bool) {
    let deadline = sh.started + sh.cfg.startup_wait;
    while std::time::Instant::now() < deadline && !sh.stopping.load(Ordering::Relaxed) {
        if sh.client().is_ok() && (!need_feed || sh.feed.is_synced()) {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn read_method(sh: &Shared, method: &str, params: &Value) -> Result<Value, Fail> {
    startup_wait(sh, matches!(method, "account.balance" | "accounts.list"));
    // 残高は購読で持っているメモリの値を返す。切断中でも、最後の値を stale の印つきで返す。
    if method == "account.balance" {
        let refresh = params["refresh"].as_bool().unwrap_or(false);
        return sh
            .feed
            .balance(params["account"].as_str(), refresh)
            .map(|mut v| {
                v.as_object_mut().map(|o| o.remove("account"));
                v
            });
    }
    let client = sh.client()?;
    let account = params["account"].as_str();
    match method {
        "accounts.list" => Ok(accounts_list(sh, &client)),
        "account.positions" => account_positions(&client, &pick_account(&client, account)?),
        "orders.list" => orders_list(&client, params["client_id"].as_str()),
        "fills.list" => fills_list(&client),
        _ => Err(Fail::new("METHOD_NOT_FOUND", method.to_string())),
    }
}

/// 1行を処理する(stdio も attach も同じ)。
fn process_line(sh: &Arc<Shared>, line: &str) {
    let line = line.trim();
    if line.is_empty() {
        return;
    }
    if line.len() > MAX_LINE {
        sh.fail(
            &Value::Null,
            Fail::new("INVALID_PARAMS", "1行が大きすぎます"),
        );
        return;
    }
    match serde_json::from_str::<Value>(line) {
        Ok(message) if message.is_object() => handle(sh, message),
        _ => sh.fail(
            &Value::Null,
            Fail::new("INVALID_PARAMS", "JSONのオブジェクトではありません"),
        ),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = match parse_args(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ibkr: {e}");
            exit(2);
        }
    };
    let feed_settings = cfg.feed.clone();
    let sh = Arc::new(Shared {
        cfg,
        out: Mutex::new(None),
        session_gen: std::sync::atomic::AtomicU64::new(0),
        session_busy: AtomicBool::new(false),
        session_close: AtomicBool::new(false),
        stream: Mutex::new((0, 0)),
        stage: AtomicU8::new(0),
        client: RwLock::new(None),
        stopping: AtomicBool::new(false),
        monitor_once: Once::new(),
        topics: Mutex::new(HashSet::new()),
        instruments: Mutex::new(HashMap::new()),
        place_lock: Mutex::new(()),
        started: std::time::Instant::now(),
        instance_id: new_instance_id(),
        started_at: now_utc(),
        feed: account_feed::Feed::new(feed_settings),
        layer3: Mutex::new(Layer3::default()),
    });
    #[cfg(unix)]
    if sh.cfg.attach {
        // attach: 常駐する。Gateway への接続と口座要約の購読は、QRP が来る前から始め、QRP が切れても続ける。
        sh.ensure_started();
        if let Err(e) = attach::serve(sh.clone()) {
            eprintln!("ibkr: {e}");
            exit(2);
        }
        return;
    }
    // stdio(spawn): 標準入出力が1つのセッション。標準入力が閉じたら終わる。
    sh.begin_session(Box::new(std::io::stdout()));
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        process_line(&sh, &line);
    }
    // 標準入力が閉じた = QRP が落ちた。孤児を残さず終わる(仕様 §2.1 必須)。
    sh.stopping.store(true, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 名乗る版は、宣言(provider.json と attach/provider.json)の版と同じ。違うと Service は
    /// 承認した宣言と動いている版が違うとして、つながない(0.6.7 が 0.6.6 を名乗った、2026-12-15)。
    #[test]
    fn the_version_said_is_the_declared_one() {
        for text in [
            include_str!("../provider.json"),
            include_str!("../attach/provider.json"),
        ] {
            let declared: Value = serde_json::from_str(text).unwrap();
            assert_eq!(declared["version"], spec(0)["provider"]["version"]);
        }
    }

    #[test]
    fn decimals_have_no_exponent_or_trailing_zero() {
        assert_eq!(dec(100.0).as_deref(), Some("100"));
        assert_eq!(dec(1234567.5).as_deref(), Some("1234567.5"));
        assert_eq!(dec(f64::NAN), None);
        assert_eq!(dec(1e21).as_deref(), Some("1000000000000000000000"));
    }

    #[test]
    fn layer3_comes_back_on_restore_farm_ok_or_data() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let mut l = Layer3::default();
        // 接続の初めのファームの OK は、切れていないので何もしない。
        assert_eq!(l.notice(2104, t0, "s"), None);
        let down = l.notice(2110, t0, "s").unwrap();
        assert!(!down.up);
        assert_eq!(down.reason, "IB_CONNECTIVITY_LOST");
        // 切れたままの重ねての知らせは出さない。
        assert_eq!(l.notice(1100, t0, "s"), None);
        // ファームの OK で戻る。
        assert_eq!(
            l.notice(2106, t0, "s").unwrap().reason,
            "IB_FARM_CONNECTION_OK"
        );
        assert!(l.down.is_none());

        // 切れる前からの購読に値が届いたら戻る。切れたあとに購読し直した直後の値では戻さない。
        let before = t0;
        let t1 = t0 + Duration::from_secs(10);
        l.notice(1100, t1, "s").unwrap();
        assert_eq!(l.data(t1 + Duration::from_secs(1)), None);
        assert_eq!(l.data(before).unwrap().reason, "IB_DATA_RECEIVED");
        assert_eq!(l.data(before), None);

        // 1101 は epoch を新しくする、1102 はしない。
        l.notice(1100, t1, "s").unwrap();
        assert!(l.notice(1101, t1, "s").unwrap().new_epoch);
        assert!(!l.notice(1102, t1, "s").unwrap().new_epoch);
    }

    #[test]
    fn live_ports_need_the_flag() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(parse_args(&args(&[])).is_ok());
        assert!(parse_args(&args(&["--port", "4001"])).is_err());
        assert!(parse_args(&args(&["--port", "7496"])).is_err());
        assert!(parse_args(&args(&["--port", "4001", "--allow-live"])).is_ok());
        assert!(parse_args(&args(&["--bogus"])).is_err());
    }

    #[test]
    fn a_filled_quantity_that_cannot_be_read_is_never_written_as_zero() {
        // 知らせがあれば、それ(0 も本当の 0)。
        assert_eq!(filled_of(Some(0.0), 0.0, false), Some(0.0));
        assert_eq!(filled_of(Some(40.0), 0.0, false), Some(40.0));
        // 知らせが無い: 有効な注文の一覧で欄が 0 なら、読めていない。0 より大きければ信じる。
        assert_eq!(filled_of(None, 0.0, false), None);
        assert_eq!(filled_of(None, 25.0, false), Some(25.0));
        // 完了した注文の一覧は、欄を信じる(0 も本当の 0)。
        assert_eq!(filled_of(None, 0.0, true), Some(0.0));
        assert_eq!(filled_of(None, 100.0, true), Some(100.0));
        // 数でない値は、どの場合も読めていない。
        assert_eq!(filled_of(Some(f64::NAN), 0.0, false), None);
        assert_eq!(filled_of(None, f64::INFINITY, true), None);
    }

    #[test]
    fn a_completed_order_is_counted_as_what_was_left_plus_what_was_filled() {
        // 完了した注文の一覧: total_quantity は「まだ約定していない数量」。出した数量は、約定と足す。
        assert_eq!(ordered_of(0.0, Some(100.0), true), 100.0);
        assert_eq!(ordered_of(60.0, Some(40.0), true), 100.0);
        assert_eq!(ordered_of(100.0, Some(0.0), true), 100.0);
        // 約定数量が読めない時、有効な注文の一覧(総数が出した数量)は、そのまま。
        assert_eq!(ordered_of(100.0, None, true), 100.0);
        assert_eq!(ordered_of(100.0, Some(30.0), false), 100.0);
    }

    #[test]
    fn order_states_map_to_the_spec() {
        assert_eq!(
            state_of(&OrderStatusKind::Submitted, 0.0, 100.0).0,
            "PENDING"
        );
        assert_eq!(
            state_of(&OrderStatusKind::Submitted, 50.0, 50.0).0,
            "PARTIALLY_FILLED"
        );
        assert_eq!(state_of(&OrderStatusKind::Filled, 100.0, 0.0).0, "FILLED");
        assert_eq!(
            state_of(&OrderStatusKind::Cancelled, 0.0, 100.0).0,
            "CANCELLED"
        );
        let (state, reason) = state_of(&OrderStatusKind::Inactive, 0.0, 100.0);
        assert_eq!(state, "REJECTED");
        assert!(reason.is_some());
    }

    #[test]
    fn exec_time_with_zone_name_becomes_utc() {
        // 東京 09:00:01 = UTC 00:00:01
        assert_eq!(
            parse_exec_time("20261119  09:00:01 Asia/Tokyo", None).as_deref(),
            Some("2026-11-19T00:00:01Z")
        );
        assert_eq!(parse_exec_time("garbage", None), None);
        assert_eq!(parse_exec_time("20261119  09:00:01", None), None); // zone が無く既定も無ければ読まない
    }

    #[test]
    fn spec_declares_the_paper_write_features() {
        let s = spec(60);
        let place = &s["features"]["orders.place"];
        assert_eq!(place["idempotency"], "order_ref");
        assert_eq!(place["order_types"][0]["kind"], "LIMIT");
        assert_eq!(place["order_types"][0]["valid"][0], "DAY");
        // QRP の朝の送信が読む形: 寄付きの成行・締め切り・東証の売買単位。
        assert_eq!(place["order_types"][1]["kind"], "MARKET");
        assert_eq!(place["order_types"][1]["session"], "OPEN");
        assert_eq!(place["cutoffs"]["MARKET_OPEN"]["time"], "08:20");
        assert_eq!(place["cutoffs"]["MARKET_OPEN"]["tz"], "Asia/Tokyo");
        assert_eq!(s["markets"]["JP"]["orders.place"]["min_unit"], 100);
        assert!(s["features"].get("orders.cancel").is_some());
        assert!(s["features"].get("x-ibkr.orders.whatif").is_some());
        assert_eq!(s["kind"], "external");
        // 相場は実装していない(口座の権限の話ではない)。
        for feature in ["market.snapshot", "market.history", "market.subscribe"] {
            assert_eq!(s["markets"]["JP"][feature]["access"], "DENIED");
        }
        // 実機で確かめていない機能を GRANTED と書かない。
        assert_ne!(s["markets"]["JP"]["orders.place"]["access"], "DENIED");
    }

    #[test]
    fn only_paper_accounts_pass_the_guard() {
        let paper = vec!["DU0000001".to_string()];
        let mixed = vec!["DU0000001".to_string(), "U0000002".to_string()];
        assert!(check_accounts(&paper, false, None, None).is_ok());
        let e = check_accounts(&mixed, false, None, None).err().unwrap();
        assert_eq!(e.code, "LIVE_NOT_ALLOWED");
        assert_eq!(e.flags(), (false, true));
        assert!(!e.message.contains("U0000002"), "口座番号を出さない");
        assert!(check_accounts(&mixed, true, None, None).is_ok());
        assert_eq!(
            check_accounts(&[], false, None, None).err().unwrap().code,
            "NOT_READY"
        );
    }

    #[test]
    fn a_gateway_without_the_expected_account_is_refused() {
        let mine = vec!["DU0001234".to_string()];
        let other = vec!["DU0009999".to_string()];
        assert!(check_accounts(&mine, false, Some("DU0001234"), None).is_ok());
        assert!(
            check_accounts(&mine, false, Some("1234"), None).is_ok(),
            "末尾4桁でよい"
        );
        let e = check_accounts(&other, false, Some("1234"), None)
            .err()
            .unwrap();
        assert_eq!(e.code, "ACCOUNT_MISMATCH");
        assert_eq!(e.flags(), (false, true));
        assert!(
            !e.message.contains("9999") && !e.message.contains("1234"),
            "口座番号を出さない"
        );
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let cfg = parse_args(&args(&["--expect-account", "1234"])).unwrap();
        assert_eq!(cfg.expect_account.as_deref(), Some("1234"));
        assert!(parse_args(&args(&["--expect-account", "34"])).is_err());
        assert!(parse_args(&args(&[])).unwrap().expect_account.is_none());
    }

    #[test]
    fn endpoint_must_be_loopback_and_paper_port() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(parse_args(&args(&["--port", "7497"])).is_ok());
        assert!(parse_args(&args(&["--port", "5000"])).is_err());
        assert!(parse_args(&args(&["--host", "192.168.0.5"])).is_err());
        assert!(parse_args(&args(&["--host", "192.168.0.5", "--allow-live"])).is_err());
    }

    /// 本番の Gateway が注意書きを開いたまま返した形(2026-12-15 21:56)を、
    /// 手元の偽の Gateway で返す: 版と時刻の後に 10141 を1通、そして切る。
    #[test]
    fn a_connection_cut_after_the_disclaimer_refusal_is_read_by_the_probe() {
        use std::io::Read;
        let serve = |refusal: &'static [u8]| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let gateway = thread::spawn(move || {
                let (mut s, _) = listener.accept().unwrap();
                let mut head = [0u8; 4];
                s.read_exact(&mut head).unwrap();
                assert_eq!(&head, b"API\0");
                let mut len = [0u8; 4];
                s.read_exact(&mut len).unwrap();
                let mut version = vec![0u8; u32::from_be_bytes(len) as usize];
                s.read_exact(&mut version).unwrap();
                assert_eq!(version, b"v100..151");
                s.write_all(&framed(b"151\x0020261215 21:56:00 JST\x00"))
                    .unwrap();
                s.read_exact(&mut len).unwrap();
                let mut start = vec![0u8; u32::from_be_bytes(len) as usize];
                s.read_exact(&mut start).unwrap();
                assert_eq!(start, b"71\x002\x00122\x00\x00", "START_API だけ");
                s.write_all(&framed(refusal)).unwrap();
                // そして切る。
            });
            (port, gateway)
        };
        let (port, gateway) = serve(
            b"4\x002\x00-1\x0010141\x00Paper trading disclaimer must first be accepted for API connection.\x00",
        );
        assert_eq!(probe_refusal("127.0.0.1", port, 122), Some(10141));
        gateway.join().unwrap();
        // ほかの断り(使用中の client id)はその番号のまま。
        let (port, gateway) = serve(b"4\x002\x00-1\x00326\x00Unable to connect\x00");
        assert_eq!(probe_refusal("127.0.0.1", port, 122), Some(326));
        gateway.join().unwrap();
        // Gateway が無ければ何も分からない。
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        assert_eq!(probe_refusal("127.0.0.1", port, 122), None);
        assert_eq!(refusal_code(b"9\x001\x001000\x00"), None);
    }

    #[test]
    fn the_paper_disclaimer_left_open_asks_for_a_human_and_no_other_code_does() {
        let notice = |code: i32| {
            ibapi::Error::Notice(ibapi::Notice {
                request_id: None,
                code,
                message: "Paper trading disclaimer must first be accepted".into(),
                error_time: None,
                advanced_order_reject_json: String::new(),
            })
        };
        assert!(!saw_code(2104));
        let f = map_err(notice(DISCLAIMER_CODE));
        assert_eq!(f.code, "TERMS_ACCEPT_REQUIRED");
        assert_eq!(f.flags(), (false, true), "待っても直らない、人の操作待ち");
        assert!(f.message.contains("10141") && !f.message.contains("DU"));
        assert!(disclaimer_pending());
        // 口座の値が届けば同意された(層3の印と同じ所で消す)。
        DISCLAIMER.store(false, Ordering::SeqCst);
        assert_eq!(map_err(notice(200)).code, "INTERNAL");
        assert!(!disclaimer_pending());
    }

    #[test]
    fn error_flags_follow_the_table() {
        assert_eq!(Fail::new("NOT_READY", "").flags(), (true, false));
        // 口座の検査の断りで止まるのは、人の操作を待つ2つだけ。ほかはつなぎ直して試し続ける(0.6.6)。
        for code in ["LIVE_NOT_ALLOWED", "ACCOUNT_MISMATCH"] {
            assert!(needs_human(&Fail::new(code, "")), "{code}");
        }
        for code in ["NOT_READY", "CONNECT", "TIMEOUT", "INTERNAL"] {
            assert!(!needs_human(&Fail::new(code, "")), "{code}");
        }
        assert_eq!(Fail::new("READ_ONLY_STAGE", "").flags(), (false, false));
        assert_eq!(Fail::new("AUTH_REQUIRED", "").flags(), (false, true));
        assert_eq!(Fail::new("READ_ONLY_GATEWAY", "").flags(), (false, true));
    }
}
