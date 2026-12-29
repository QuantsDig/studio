//! GMOコインの暗号資産の公開 WebSocket(`wss://api.coin.z.com/ws/public/v1`)の `trades`(約定)と
//! `ticker`(最新レート)を受け続け、QRP へ通知 `market.ticks`・`market.quote` として流す(0.2.0)。
//! 骨組みは provider-gmo-fx の ws.rs と同じ。
//!
//! - 購読(`subscribe`)が来たら、裏のスレッドが WebSocket につなぎ、頼まれた (channel, 銘柄) を
//!   1秒に1回まで(API 文書: 同じ IP からの subscribe・unsubscribe は1秒に1回まで)購読する。
//! - 届いた約定・レートは、間引かずにそのまま1件ずつ通知にする。
//! - `ticker` の `timestamp` は API 文書で「約定時のタイムスタンプ」。気配(bid・ask)が変わった時刻
//!   ではない。通知の `t` はこの値のまま、`x-t_is` で知らせる。
//! - GMO はサーバーから1分に1回 ping を送り、3回続けて pong が無いと切る。pong は tungstenite が
//!   読むたびに返す。読む待ちは [`READ_WAIT`] で区切り、新しく頼まれた購読をはさむ。
//! - 何も届かない(約定も GMO の ping も)まま [`SILENCE_MAX`] たったら、切れたものとして
//!   つなぎ直す。相手が黙って消えた TCP は、読む待ちが区切れるだけで誤りにならないため。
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

pub const WS_URL: &str = "wss://api.coin.z.com/ws/public/v1";
/// 1回の読みで待つ長さ。これごとに、新しく頼まれた購読をはさむ。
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

/// 約定の channel(通知 `market.ticks`)。
pub const TRADES: &str = "trades";
/// 最新レートの channel(通知 `market.quote`)。
pub const TICKER: &str = "ticker";

/// GMO の1件を (channel, 銘柄, 通知のトピック, 通知の `data`) にする。読めなければ None
/// (購読の確認や、エラーの文は通知にしない)。
pub fn message_of(text: &str) -> Option<(&'static str, String, &'static str, Value)> {
    let v: Value = serde_json::from_str(text).ok()?;
    let symbol = v["symbol"].as_str()?;
    let t = v["timestamp"].as_str()?;
    let decimal = |key: &str| v[key].as_str().filter(|s| crate::gmo::is_decimal(s));
    match v["channel"].as_str()? {
        TRADES => {
            let side = v["side"]
                .as_str()
                .filter(|s| matches!(*s, "BUY" | "SELL"))?;
            Some((
                TRADES,
                symbol.to_string(),
                "market.ticks",
                json!({"symbol": symbol, "price": decimal("price")?, "side": side,
                    "size": decimal("size")?, "t": t}),
            ))
        }
        TICKER => Some((
            TICKER,
            symbol.to_string(),
            "market.quote",
            json!({"symbol": symbol, "bid": decimal("bid")?, "ask": decimal("ask")?, "t": t,
                "x-last": decimal("last"), "x-t_is": "LAST_TRADE"}),
        )),
        _ => None,
    }
}

/// WebSocket の受け手。購読が来るまでは何もつながない。
pub struct Streamer {
    url: String,
    /// 頼まれた (channel, 銘柄)(増えるだけ。QRP は接続のたびに頼み直す)。
    wanted: Mutex<BTreeSet<(String, String)>>,
    started: AtomicBool,
    /// 何も届かないまま、これだけたったらつなぎ直す。
    silence_max: Duration,
}

impl Streamer {
    pub fn new(url: &str) -> Streamer {
        Streamer {
            url: url.to_string(),
            wanted: Mutex::new(BTreeSet::new()),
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

    /// channel の銘柄を頼み、まだなら裏のスレッドを始める。
    pub fn want(self: &Arc<Self>, channel: &str, symbols: &[&str], emitter: &Arc<Emitter>) {
        lock(&self.wanted).extend(symbols.iter().map(|s| (channel.to_string(), s.to_string())));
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
                eprintln!("gmo-coin: WebSocket のスレッドを作れません: {e}");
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
                    eprintln!("gmo-coin: WebSocket につながりました");
                    emitter.emit("session", layer3("UP", "CONNECTED"));
                    self.serve(ws, emitter)
                }
                Err(e) => format!("つなげません: {e}"),
            };
            eprintln!("gmo-coin: WebSocket が切れました: {reason}");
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
        let mut subscribed: BTreeSet<(String, String)> = BTreeSet::new();
        // 1件でも届いた (channel, 銘柄)(購読が通ったと分かるもの)。
        let mut confirmed: BTreeSet<(String, String)> = BTreeSet::new();
        let mut last_asked: Option<(String, String)> = None;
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
            // 頼まれていてまだの購読を1つ、間隔を空けて送る。
            let next = lock(&self.wanted).difference(&subscribed).next().cloned();
            if let Some(key) = next
                && last_subscribe.is_none_or(|at| at.elapsed() >= gap)
            {
                let (channel, symbol) = &key;
                let ask = json!({"command": "subscribe", "channel": channel, "symbol": symbol});
                if let Err(e) = ws.send(Message::text(ask.to_string())) {
                    return format!("購読を送れません: {e}");
                }
                last_subscribe = Some(Instant::now());
                last_asked = Some(key.clone());
                subscribed.insert(key);
            }
            let read = ws.read();
            if read.is_ok() {
                last_rx = Instant::now();
            }
            match read {
                Ok(Message::Text(text)) => match message_of(text.as_str()) {
                    Some((channel, symbol, topic, data)) => {
                        if confirmed.insert((channel.to_string(), symbol)) {
                            gap = SUBSCRIBE_GAP;
                        }
                        emitter.emit(topic, data)
                    }
                    // 約定・レートでない文(エラーなど)。値は含まないので、そのまま残す。
                    None => {
                        let said = text.as_str().chars().take(200).collect::<String>();
                        // GMO の断り({"error": "ERR-5003 …"} など)は、どの購読かを言わない。購読は
                        // 間隔を空けて1つずつ送るので、まだ何も来ていない直前の購読への断りと
                        // みて、間隔を倍にして頼み直す(黙ってその購読だけ届かないままにしない)。
                        match last_asked
                            .take()
                            .filter(|s| !confirmed.contains(s) && is_refusal(text.as_str()))
                        {
                            Some(key) => {
                                gap = (gap * 2).min(RESUBSCRIBE_GAP_MAX);
                                eprintln!(
                                    "gmo-coin: WebSocket: 購読が断られました({said})。{} {} を {}秒後に頼み直します",
                                    key.0,
                                    key.1,
                                    gap.as_secs_f32()
                                );
                                subscribed.remove(&key);
                            }
                            None => eprintln!("gmo-coin: WebSocket: {said}"),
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
