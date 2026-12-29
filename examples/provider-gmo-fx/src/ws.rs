//! GMOコインの外国為替FXの公開 WebSocket(`wss://forex-api.coin.z.com/ws/public/v1`)の
//! `ticker` を受け続け、QRP へ通知 `market.quote` として流す(0.3.0)。
//!
//! - 購読(`subscribe` の `market.quote`)が来たら、裏のスレッドが WebSocket につなぎ、頼まれた
//!   ペアを1秒に1回まで(GMO: 同じ IP からの subscribe・unsubscribe は1秒に1回まで)購読する。
//! - 届いた ticker は、間引かずにそのまま1件ずつ通知にする(足の高値・安値を QRP が組むため)。
//! - GMO はサーバーから1分に1回 ping を送り、3回続けて pong が無いと切る。pong は tungstenite が
//!   読むたびに返す。読む待ちは [`READ_WAIT`] で区切り、新しく頼まれたペアの購読をはさむ。
//! - 何も届かない(ticker も GMO の ping も)まま [`SILENCE_MAX`] たったら、切れたものとして
//!   つなぎ直す(0.4.1)。相手が黙って消えた TCP は、読む待ちが区切れるだけで誤りにならないため。
//! - 切れたら epoch を新しくし(QRP は欠けがあったと分かる)、2・4・8…60 秒待ってつなぎ直す。
//!   切れた・つながったは通知 `session`(層3)で知らせる。
//! - 値は保存しない。ログ(標準エラー)に値を書かない。

use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::Write;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

pub const WS_URL: &str = "wss://forex-api.coin.z.com/ws/public/v1";
/// 1回の読みで待つ長さ。これごとに、新しく頼まれたペアの購読をはさむ。
const READ_WAIT: Duration = Duration::from_millis(500);
/// GMO への subscribe の間隔(1秒に1回まで、の余白つき)。
const SUBSCRIBE_GAP: Duration = Duration::from_millis(1_100);
/// 購読が断られたあと、頼み直すまでの間隔の上限(断られるたびに倍にする)。
const RESUBSCRIBE_GAP_MAX: Duration = Duration::from_secs(30);
/// これだけ何も届かなければ、つなぎ直す。GMO は1分に1回 ping を送るので、2回半ぶん。
pub const SILENCE_MAX: Duration = Duration::from_secs(150);
/// つなぎ直すまでの待ちの上限。
const BACKOFF_MAX: Duration = Duration::from_secs(60);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 標準出力への1行と、通知の (epoch, seq)。応答と通知が同じ出力に混ざらないよう1つの鍵で書く。
pub struct Emitter {
    out: Mutex<Box<dyn Write + Send>>,
    /// (epoch の番号, 最後の seq)。
    seq: Mutex<(u64, u64)>,
    clock: Box<dyn Fn() -> String + Send + Sync>,
}

impl Emitter {
    pub fn new(
        out: Box<dyn Write + Send>,
        epoch: u64,
        clock: Box<dyn Fn() -> String + Send + Sync>,
    ) -> Emitter {
        Emitter {
            out: Mutex::new(out),
            seq: Mutex::new((epoch, 0)),
            clock,
        }
    }

    pub fn write(&self, v: &Value) {
        let mut out = lock(&self.out);
        let _ = writeln!(out, "{v}");
        let _ = out.flush();
    }

    /// 通知を1件。seq は epoch の中で1から増える。
    pub fn emit(&self, topic: &str, data: Value) {
        let mut seq = lock(&self.seq);
        seq.1 += 1;
        let message = json!({"event": topic, "epoch": format!("e{}", seq.0), "seq": seq.1,
            "at": (self.clock)(), "data": data});
        self.write(&message);
    }

    /// 欠けがあった: epoch を進め、seq を数え直す。
    pub fn new_epoch(&self) {
        let mut seq = lock(&self.seq);
        *seq = (seq.0 + 1, 0);
    }

    /// いまの epoch の名前(`hello` が返す)。
    pub fn epoch(&self) -> String {
        format!("e{}", lock(&self.seq).0)
    }
}

/// GMO の ticker の1件を、通知 `market.quote` の `data` にする。読めなければ None
/// (購読の確認や、エラーの文は通知にしない)。
pub fn quote_of(text: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(text).ok()?;
    let symbol = v["symbol"].as_str()?;
    let decimal = |key: &str| v[key].as_str().filter(|s| crate::gmo::is_decimal(s));
    Some(
        json!({"symbol": symbol, "bid": decimal("bid")?, "ask": decimal("ask")?,
        "t": v["timestamp"].as_str()?, "x-status": v["status"].as_str().unwrap_or("")}),
    )
}

/// WebSocket の受け手。購読が来るまでは何もつながない。
pub struct Streamer {
    url: String,
    /// 頼まれたペア、頼まれた順(増えるだけ。QRP は接続のたびに頼み直す)。購読はこの順に
    /// 1秒に1つなので、先に頼まれたペア(QRP は USD_JPY から)が先に届く。
    wanted: Mutex<Vec<String>>,
    started: AtomicBool,
    /// 何も届かないまま、これだけたったらつなぎ直す。
    silence_max: Duration,
}

impl Streamer {
    pub fn new(url: &str) -> Streamer {
        Streamer {
            url: url.to_string(),
            wanted: Mutex::new(Vec::new()),
            started: AtomicBool::new(false),
            silence_max: SILENCE_MAX,
        }
    }

    /// 黙っている長さの上限を変える(テスト用)。
    #[cfg(test)]
    pub fn with_silence_max(mut self, silence_max: Duration) -> Streamer {
        self.silence_max = silence_max;
        self
    }

    /// ペアを頼み、まだなら裏のスレッドを始める。
    pub fn want(self: &Arc<Self>, symbols: &[&str], emitter: &Arc<Emitter>) {
        {
            let mut wanted = lock(&self.wanted);
            for s in symbols {
                if !wanted.iter().any(|w| w == s) {
                    wanted.push(s.to_string());
                }
            }
        }
        if self
            .started
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            let (me, emitter) = (Arc::clone(self), Arc::clone(emitter));
            let spawned = std::thread::Builder::new()
                .name("gmo-ws".into())
                .spawn(move || me.run(&emitter));
            if let Err(e) = spawned {
                eprintln!("gmo-fx: WebSocket のスレッドを作れません: {e}");
                self.started.store(false, Ordering::SeqCst);
            }
        }
    }

    fn run(&self, emitter: &Emitter) {
        let mut backoff = Duration::from_secs(2);
        loop {
            let started = Instant::now();
            let reason = match tungstenite::connect(self.url.as_str()) {
                Ok((ws, _)) => {
                    eprintln!("gmo-fx: WebSocket につながりました");
                    emitter.emit("session", layer3("UP", "CONNECTED"));
                    self.serve(ws, emitter)
                }
                Err(e) => format!("つなげません: {e}"),
            };
            eprintln!("gmo-fx: WebSocket が切れました: {reason}");
            emitter.new_epoch();
            emitter.emit("session", layer3("DOWN", "SOURCE_DISCONNECTED"));
            // 長くつながっていたなら、待ちは最初から。
            if started.elapsed() > BACKOFF_MAX {
                backoff = Duration::from_secs(2);
            }
            std::thread::sleep(backoff);
            backoff = (backoff * 2).min(BACKOFF_MAX);
        }
    }

    /// つながっている間。切れた理由を返す。
    fn serve(&self, mut ws: WebSocket<MaybeTlsStream<TcpStream>>, emitter: &Emitter) -> String {
        let timeout = match ws.get_mut() {
            MaybeTlsStream::Plain(s) => s.set_read_timeout(Some(READ_WAIT)),
            MaybeTlsStream::Rustls(s) => s.get_mut().set_read_timeout(Some(READ_WAIT)),
            _ => Ok(()),
        };
        if let Err(e) = timeout {
            return format!("読む待ちを決められません: {e}");
        }
        let mut subscribed: BTreeSet<String> = BTreeSet::new();
        // ticker が1件でも届いたペア(購読が通ったと分かるもの)。
        let mut confirmed: BTreeSet<String> = BTreeSet::new();
        let mut last_asked: Option<String> = None;
        let mut gap = SUBSCRIBE_GAP;
        let mut last_subscribe: Option<Instant> = None;
        let mut last_rx = Instant::now();
        loop {
            if last_rx.elapsed() >= self.silence_max {
                return format!(
                    "{}秒、何も届きません(ping も)。つなぎ直します",
                    self.silence_max.as_secs()
                );
            }
            // 頼まれていてまだのペアを1つ、間隔を空けて購読する。
            let next = lock(&self.wanted)
                .iter()
                .find(|s| !subscribed.contains(*s))
                .cloned();
            if let Some(symbol) = next
                && last_subscribe.is_none_or(|at| at.elapsed() >= gap)
            {
                let ask = json!({"command": "subscribe", "channel": "ticker", "symbol": symbol});
                if let Err(e) = ws.send(Message::text(ask.to_string())) {
                    return format!("購読を送れません: {e}");
                }
                last_subscribe = Some(Instant::now());
                last_asked = Some(symbol.clone());
                subscribed.insert(symbol);
            }
            let read = ws.read();
            if read.is_ok() {
                last_rx = Instant::now();
            }
            match read {
                Ok(Message::Text(text)) => match quote_of(text.as_str()) {
                    Some(data) => {
                        if let Some(symbol) = data["symbol"].as_str()
                            && confirmed.insert(symbol.to_string())
                        {
                            gap = SUBSCRIBE_GAP;
                        }
                        emitter.emit("market.quote", data)
                    }
                    // ticker でない文(エラーなど)。値は含まないので、そのまま残す。
                    None => {
                        let said = text.as_str().chars().take(200).collect::<String>();
                        // GMO の断り({"error": "ERR-5003 …"} など)は、どのペアかを言わない。購読は
                        // 間隔を空けて1つずつ送るので、まだ ticker の来ていない直前のペアへの断りと
                        // みて、間隔を倍にして頼み直す(黙ってそのペアだけ届かないままにしない)。
                        match last_asked
                            .take()
                            .filter(|s| !confirmed.contains(s) && is_refusal(text.as_str()))
                        {
                            Some(symbol) => {
                                subscribed.remove(&symbol);
                                gap = (gap * 2).min(RESUBSCRIBE_GAP_MAX);
                                eprintln!(
                                    "gmo-fx: WebSocket: 購読が断られました({said})。{symbol} を {}秒後に頼み直します",
                                    gap.as_secs_f32()
                                );
                            }
                            None => eprintln!("gmo-fx: WebSocket: {said}"),
                        }
                    }
                },
                Ok(Message::Close(frame)) => return format!("GMO が閉じました: {frame:?}"),
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => return e.to_string(),
            }
        }
    }
}

/// GMO の WebSocket の断りの文か(`{"error": "…"}`)。
fn is_refusal(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|v| v.get("error").is_some())
}

fn layer3(state: &str, reason: &str) -> Value {
    json!({"layer": 3, "state": state, "reason": reason, "needs_human": false,
        "retryable": true, "planned": false})
}
