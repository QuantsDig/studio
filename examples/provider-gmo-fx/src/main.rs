//! GMOコインの外国為替FXの公開 API から、1分足の履歴(BID・ASK)を返すプロバイダ(Provider Spec 0.2)。
//!
//! - **キーは要らない**(0.7.0)。この木の部分は公開 API(`/public/…`)と公開 WebSocket だけを読み、
//!   認証の見出しも口座の読み取り・注文も、ここのコードに無い。
//! - `market.snapshot` は全ペアの最新の BID・ASK(`/v1/ticker`、0.2.0)。保存しない。
//! - `subscribe` の `market.quote` で、公開 WebSocket の ticker を通知として流す(0.3.0、ws.rs)。
//! - `market.history` は GMO の1日(日本時間 6:00 区切り)ずつ、BID と ASK を1回ずつ取り、同じ時刻の足だけを並べて返す。
//! - GMO への要求は既定で1秒に1回まで(`--gap-ms`、1000 未満は受け付けない)。
//! - 口座の読み取り・注文は、この木には無い別の部分(Cargo の `account` 機能。作者の配る版にだけ入る)。

#[cfg(feature = "account")]
#[path = "../account/mod.rs"]
mod account;
mod gmo;
#[cfg(test)]
mod tests;
mod ws;

use gmo::{Client, FetchError, Side};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::BufRead;
use std::process::exit;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;
use time::format_description::well_known::Rfc3339;
use time::{Date, OffsetDateTime, Time, UtcOffset};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const NAME: &str = "gmo-fx";
#[cfg(feature = "account")]
const MODE: &str = account::MODE;
#[cfg(not(feature = "account"))]
const MODE: &str = "公開 API だけ";
const DATASET: &str = "fx.m1";
const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 86_400_000;
/// 終わった分の足が GMO の答えに載るまでの遅れを見込む幅の既定(`--final-lag-s` で替える)。
/// これより新しい足は確定に数えない。QRP は final_through から続きを頼むので、遅れて載る足を
/// 取りこぼさないための余白。
const FINAL_LAG_MS: i64 = 5 * MINUTE_MS;
/// GMO の1日の始まりは日本時間 6:00 = UTC 21:00(前日)。UTC の日付に3時間足すと GMO の日付になる。
const DAY_SHIFT_MS: i64 = 3 * 3_600_000;
/// 1分足を取れる最初の GMO の日(API 文書: date は 20231028 以降)。
const FIRST_DAY: Date = time::macros::date!(2023 - 10 - 28);
/// FIRST_DAY より後に始まる通貨ペアと、その最初の GMO の日。これより前の日は GMO が 404 を返す
/// (EUR_GBP は 2026-05-17 以前が 404、05-18 から足がある。2026-11-26 に公開 API で確かめた)。
const LATE_FIRST_DAYS: [(&str, Date); 1] = [("EUR_GBP", time::macros::date!(2026 - 05 - 18))];

/// 通貨ペアの足を取れる最初の GMO の日。
fn first_day(symbol: &str) -> Date {
    LATE_FIRST_DAYS
        .iter()
        .find(|(s, _)| *s == symbol)
        .map_or(FIRST_DAY, |(_, d)| *d)
}
/// GMO の外国為替FXの通貨ペアのうち、QRP の通貨ペアの表(qrp_data::FX_PAIRS)にもあるもの。
/// GMO の一覧(`/public/v1/symbols`、2026-11-24 に21個)と突き合わせた。
const SYMBOLS: [&str; 12] = [
    "USD_JPY", "EUR_JPY", "GBP_JPY", "AUD_JPY", "NZD_JPY", "CAD_JPY", "CHF_JPY", "EUR_USD",
    "GBP_USD", "AUD_USD", "NZD_USD", "EUR_GBP",
];

struct Config {
    gap: Duration,
    base: String,
    final_lag_ms: i64,
    ws_url: String,
}

fn parse_args(args: &[String]) -> Result<Config, String> {
    let mut cfg = Config {
        gap: Duration::from_millis(1000),
        base: gmo::BASE_URL.to_string(),
        final_lag_ms: FINAL_LAG_MS,
        ws_url: ws::WS_URL.to_string(),
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{a} に値がありません"))
        };
        match a.as_str() {
            "--gap-ms" => {
                let ms: u64 = value()?
                    .parse()
                    .map_err(|_| "--gap-ms は整数".to_string())?;
                if ms < 1000 {
                    return Err("--gap-ms は 1000 以上(GMO へは1秒に1回まで)".into());
                }
                cfg.gap = Duration::from_millis(ms);
            }
            // 確定に数える足の遅れ(秒)。0、または 60 の倍数で 60〜600。0 は直前に終わった分の
            // 足まで(次の分の足が載っていて、読み直して値が同じときだけ)。
            "--final-lag-s" => {
                let lag: i64 = value()?
                    .parse()
                    .map_err(|_| "--final-lag-s は整数".to_string())?;
                if lag != 0 && (!(60..=600).contains(&lag) || lag % 60 != 0) {
                    return Err("--final-lag-s は 0 か、60 の倍数で 60〜600".into());
                }
                cfg.final_lag_ms = lag * 1000;
            }
            // 試験用(偽の WebSocket)。宣言ファイルには書かない。
            "--ws-url" => {
                let url = value()?;
                if !(url.starts_with("wss://") || url.starts_with("ws://127.0.0.1")) {
                    return Err("--ws-url は wss:// か ws://127.0.0.1 だけ".into());
                }
                cfg.ws_url = url;
            }
            // 試験用(偽のサーバー)。宣言ファイルには書かない。
            "--base-url" => {
                let url = value()?;
                if !(url.starts_with("https://") || url.starts_with("http://127.0.0.1")) {
                    return Err("--base-url は https:// か http://127.0.0.1 だけ".into());
                }
                cfg.base = url;
            }
            other => return Err(format!("知らない引数: {other}")),
        }
    }
    Ok(cfg)
}

#[derive(Debug)]
struct Fail {
    code: &'static str,
    message: String,
    /// 仕様 §5.1 の `detail`(任意)。`x-` で始まる欄だけを入れる。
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

    /// `detail` を付ける(受け手は知らない欄を無視するので、`code` の読み方は変わらない)。
    #[cfg_attr(not(feature = "account"), allow(dead_code))] // 使うのは口座の部分だけ
    fn with_detail(mut self, detail: Value) -> Self {
        self.detail = Some(detail);
        self
    }

    fn to_json(&self) -> Value {
        let retryable = matches!(
            self.code,
            "CONNECT" | "TIMEOUT" | "RATE_LIMITED" | "NOT_READY"
        );
        let needs_human = matches!(
            self.code,
            "AUTH_REQUIRED" | "TRADE_LOCK" | "TERMS_ACCEPT_REQUIRED"
        );
        let mut out = json!({"code": self.code, "message": self.message, "retryable": retryable, "needs_human": needs_human});
        if let Some(detail) = &self.detail {
            out["detail"] = detail.clone();
        }
        out
    }
}

/// GMO の答えが「いまは受けられない」(メンテナンス・混雑)の印を持つか。
fn is_temporary(message: &str) -> bool {
    ["ERR-5201", "ERR-5202", "ERR-5003"]
        .iter()
        .any(|c| message.contains(c))
}

impl From<FetchError> for Fail {
    fn from(e: FetchError) -> Self {
        match e {
            FetchError::Unreachable(m) => {
                Fail::new("CONNECT", format!("GMOコインに届きません: {m}"))
            }
            FetchError::RateLimited(m) => {
                Fail::new("RATE_LIMITED", format!("GMOコインの回数の上限: {m}"))
            }
            // メンテナンス中(ERR-5201 定期、ERR-5202 臨時)・混雑(ERR-5003)は、キーでなく時間の問題なので
            // やり直せる(CONNECT)。
            FetchError::Refused(m) if is_temporary(&m) => Fail::new(
                "CONNECT",
                format!("GMOコインがメンテナンス中か混んでいます: {m}"),
            ),
            FetchError::Refused(m) => Fail::new("UNKNOWN", format!("GMOコインが断りました: {m}")),
            FetchError::BadAnswer(m) => {
                Fail::new("INTERNAL", format!("GMOコインの答えが読めません: {m}"))
            }
        }
    }
}

pub struct Provider {
    client: Client,
    /// 応答と通知を書く先(WebSocket のスレッドと分け合う)。
    emitter: Arc<ws::Emitter>,
    streamer: Arc<ws::Streamer>,
    stage: AtomicU8,
    final_lag_ms: i64,
    /// 「今」。試験では固定する。
    clock: Box<dyn Fn() -> OffsetDateTime + Send + Sync>,
    /// 口座の部分の状態(口座の部分が入った版だけ)。
    #[cfg(feature = "account")]
    account: account::State,
}

impl Provider {
    fn new(
        client: Client,
        emitter: Arc<ws::Emitter>,
        streamer: Arc<ws::Streamer>,
        final_lag_ms: i64,
        clock: Box<dyn Fn() -> OffsetDateTime + Send + Sync>,
    ) -> Self {
        Provider {
            client,
            emitter,
            streamer,
            stage: AtomicU8::new(0),
            final_lag_ms,
            clock,
            #[cfg(feature = "account")]
            account: account::State::new(),
        }
    }

    /// 値を渡す前の門。相場はキーも私的 API も使わないので、どちらの版も何も確かめない(キーの確かめは、
    /// 口座の部分が口座・注文の呼びのときにだけ行う)。
    #[allow(clippy::unused_self)]
    fn market_gate(&self) -> Result<(), Fail> {
        Ok(())
    }

    fn write(&self, v: &Value) {
        self.emitter.write(v);
    }

    fn handle(&self, line: &str) -> bool {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            self.write(&json!({"id": null, "error": Fail::new("INVALID_PARAMS", "JSON ではありません").to_json()}));
            return true;
        };
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
        let result = match message["method"].as_str() {
            Some("hello") => self.hello(&params),
            Some("spec") => Ok(self.spec()),
            Some("ping") => Ok(json!({"at": rfc3339((self.clock)())})),
            Some("shutdown") => {
                self.write(&json!({"id": id, "result": {}}));
                return false;
            }
            Some("market.history") => self.history(&params),
            Some("market.snapshot") => self.snapshot(&params),
            Some("subscribe") => self.subscribe(&params),
            Some("unsubscribe") => Ok(json!({})),
            #[cfg(feature = "account")]
            Some(m) if account::is_trade(m) => self.account_call(m, &params),
            Some(other) => Err(Fail::new(
                "METHOD_NOT_FOUND",
                format!("知らないメソッド: {other}"),
            )),
            None => Err(Fail::new("INVALID_PARAMS", "method は文字列")),
        };
        match result {
            Ok(v) => self.write(&json!({"id": id, "result": v})),
            Err(f) => self.write(&json!({"id": id, "error": f.to_json()})),
        }
        true
    }

    fn hello(&self, params: &Value) -> Result<Value, Fail> {
        let range = &params["protocol"];
        let (Some(low), Some(high)) = (
            range["min"].as_str().and_then(version),
            range["max"].as_str().and_then(version),
        ) else {
            return Err(Fail::new("INVALID_PARAMS", "protocol は {min, max}"));
        };
        // 話せるのは 0.2 だけ(datasets と market.history の形は 0.2 で決まった)。
        if !(low <= (0, 2) && (0, 2) <= high) {
            return Err(Fail::new("PROTOCOL_MISMATCH", "話せる版は 0.2 だけです"));
        }
        let stage = params["stage"].as_u64().unwrap_or(0).min(4) as u8;
        self.stage.store(stage, Ordering::Relaxed);
        #[cfg(feature = "account")]
        self.account_hello(params);
        let now = (self.clock)();
        Ok(
            json!({"protocol": "0.2", "provider": {"name": NAME, "version": VERSION},
                  "epoch": self.emitter.epoch(), "now": rfc3339(now)}),
        )
    }

    fn history(&self, params: &Value) -> Result<Value, Fail> {
        if self.stage.load(Ordering::Relaxed) < 1 {
            return Err(Fail::new(
                "READ_ONLY_STAGE",
                "market.history は stage 1 以上で使えます",
            ));
        }
        self.market_gate()?;
        if params["dataset"].as_str() != Some(DATASET)
            || params["granularity"].as_str() != Some("MIN1")
        {
            return Err(Fail::new(
                "NOT_SUPPORTED",
                "宣言しているのは dataset fx.m1 の MIN1 だけです",
            ));
        }
        let symbol = params["symbol"].as_str().unwrap_or("");
        if !SYMBOLS.contains(&symbol) {
            return Err(Fail::new(
                "INVALID_PARAMS",
                format!("宣言した symbols にない銘柄: {symbol}"),
            ));
        }
        let from = minute_param(params, "from")?;
        let to = minute_param(params, "to")?;
        if from >= to {
            return Err(Fail::new("INVALID_PARAMS", "from < to にしてください"));
        }
        let now_ms = ms_of((self.clock)());
        let mut final_through = now_ms - now_ms.rem_euclid(MINUTE_MS) - self.final_lag_ms;
        let start = from.max(day_start(first_day(symbol)));
        let mut result = json!({"rows": [], "final_through": rfc3339_ms(final_through)});
        if start >= to || start >= now_ms {
            return Ok(result);
        }
        let day = gmo_day(start);
        let stop = to.min(day_start(day) + DAY_MS);
        let date = format!(
            "{:04}{:02}{:02}",
            day.year(),
            u8::from(day.month()),
            day.day()
        );
        let read = || -> Result<(Side1, Side1), Fail> {
            let bid = self.client.minute_bars(symbol, Side::Bid, &date)?;
            let ask = self.client.minute_bars(symbol, Side::Ask, &date)?;
            Ok((bid.into_iter().collect(), ask.into_iter().collect()))
        };
        let (mut bid, mut ask) = read()?;
        // 遅れ 0(`--final-lag-s 0`): 直前に終わった分の足 `last` を確定に数えるのは、
        // 次の分の足がもう BID・ASK の両方に載っていて(`last` は終わっている)、読み直しても
        // `last` の値が変わらないときだけ。でなければ `last` は次の回に回す(0.2.0)。
        if self.final_lag_ms == 0 {
            let last = final_through - MINUTE_MS;
            if start <= last && last < stop {
                let begun = |side: &Side1| side.range(final_through..).next().is_some();
                let check = if !(begun(&bid) && begun(&ask)) {
                    "not_begun"
                } else {
                    let (bid2, ask2) = read()?;
                    let same =
                        bid.get(&last) == bid2.get(&last) && ask.get(&last) == ask2.get(&last);
                    (bid, ask) = (bid2, ask2);
                    if same { "same" } else { "changed" }
                };
                if check != "same" {
                    final_through = last;
                    result["final_through"] = json!(rfc3339_ms(final_through));
                }
                result["x-recheck"] = json!(check);
                eprintln!("gmo-fx: {symbol} {}: 読み直し {check}", rfc3339_ms(last));
            }
        }
        let rows: Vec<Value> = bid
            .into_iter()
            .filter(|(t, _)| start <= *t && *t < stop && t.rem_euclid(MINUTE_MS) == 0)
            .filter_map(|(t, b)| {
                ask.get(&t)
                    .map(|a| json!({"t": rfc3339_ms(t), "bid": b, "ask": a}))
            })
            .collect();
        result["rows"] = Value::Array(rows);
        if stop < to {
            result["next_from"] = json!(rfc3339_ms(stop));
        }
        Ok(result)
    }
}

impl Provider {
    /// `market.snapshot` `{"keys"?: [通貨ペア]}`: 宣言した通貨ペアの最新の BID・ASK(GMO の
    /// `/v1/ticker` を1回)。`keys` が無ければ全部。値は10進の文字列、`t` は GMO の時刻のまま。
    /// 何も保存しない(QRP も保存しない。画面の今の値のため)。
    fn snapshot(&self, params: &Value) -> Result<Value, Fail> {
        if self.stage.load(Ordering::Relaxed) < 1 {
            return Err(Fail::new(
                "READ_ONLY_STAGE",
                "market.snapshot は stage 1 以上で使えます",
            ));
        }
        self.market_gate()?;
        let keys: Vec<&str> = match &params["keys"] {
            Value::Null => SYMBOLS.to_vec(),
            Value::Array(keys) => {
                let mut picked = Vec::new();
                for key in keys {
                    match key.as_str() {
                        Some(k) if SYMBOLS.contains(&k) => picked.push(k),
                        _ => {
                            return Err(Fail::new(
                                "INVALID_PARAMS",
                                format!("宣言した symbols にない銘柄: {key}"),
                            ));
                        }
                    }
                }
                picked
            }
            _ => return Err(Fail::new("INVALID_PARAMS", "keys は文字列の配列")),
        };
        let quotes: Vec<Value> = self
            .client
            .ticker()?
            .into_iter()
            .filter(|q| keys.contains(&q.symbol.as_str()))
            .map(|q| {
                json!({"symbol": q.symbol, "bid": q.bid, "ask": q.ask, "t": q.timestamp,
                    "x-status": q.status})
            })
            .collect();
        Ok(json!({"quotes": quotes, "as_of": rfc3339((self.clock)())}))
    }
}

/// 片側の1分足: 始まりの時刻 → [始値, 高値, 安値, 終値]。
type Side1 = BTreeMap<i64, [String; 4]>;

impl Provider {
    /// `subscribe`: `market.quote`(`keys` は通貨ペア。なければ宣言した全部)だけを受け、
    /// WebSocket の ticker を流し始める(0.3.0)。ほかのトピックは NOT_SUPPORTED。
    fn subscribe(&self, params: &Value) -> Result<Value, Fail> {
        let topics = params["topics"]
            .as_array()
            .ok_or_else(|| Fail::new("INVALID_PARAMS", "topics は配列"))?;
        let (mut granted, mut denied) = (Vec::new(), Vec::new());
        for t in topics {
            let topic = t["topic"].as_str().unwrap_or("");
            if topic != "market.quote" {
                denied.push(json!({"topic": t.get("topic").cloned().unwrap_or_else(|| t.clone()), "reason": "NOT_SUPPORTED"}));
                continue;
            }
            if self.stage.load(Ordering::Relaxed) < 1 {
                denied.push(json!({"topic": topic, "reason": "READ_ONLY_STAGE"}));
                continue;
            }
            if self.market_gate().is_err() {
                denied.push(json!({"topic": topic, "reason": "AUTH_REQUIRED"}));
                continue;
            }
            let keys: Vec<&str> = match &t["keys"] {
                Value::Null => SYMBOLS.to_vec(),
                Value::Array(keys) => keys
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|k| SYMBOLS.contains(k))
                    .collect(),
                _ => Vec::new(),
            };
            if keys.is_empty() {
                denied.push(json!({"topic": topic, "reason": "INVALID_PARAMS"}));
                continue;
            }
            self.streamer.want(&keys, &self.emitter);
            granted.push(json!({"topic": topic, "keys": keys}));
        }
        Ok(json!({"granted": granted, "denied": denied}))
    }
}

fn version(text: &str) -> Option<(u32, u32)> {
    let (a, b) = text.split_once('.')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

fn minute_param(params: &Value, key: &str) -> Result<i64, Fail> {
    let text = params[key]
        .as_str()
        .ok_or_else(|| Fail::new("INVALID_PARAMS", format!("{key} は RFC 3339 の文字列")))?;
    let at = OffsetDateTime::parse(text, &Rfc3339).map_err(|_| {
        Fail::new(
            "INVALID_PARAMS",
            format!("{key} が RFC 3339 ではありません"),
        )
    })?;
    let ms = ms_of(at);
    if ms.rem_euclid(MINUTE_MS) != 0 {
        return Err(Fail::new(
            "INVALID_PARAMS",
            format!("{key} は分の始まりにしてください"),
        ));
    }
    Ok(ms)
}

fn ms_of(at: OffsetDateTime) -> i64 {
    (at.unix_timestamp_nanos() / 1_000_000) as i64
}

/// UTC のミリ秒が属する GMO の日(日本時間 6:00 から翌 6:00)。
fn gmo_day(ms: i64) -> Date {
    let at = OffsetDateTime::from_unix_timestamp((ms + DAY_SHIFT_MS).div_euclid(1000))
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);
    at.date()
}

/// GMO の日の始まり(UTC のミリ秒)= 前日の UTC 21:00。
fn day_start(day: Date) -> i64 {
    let midnight = day.with_time(Time::MIDNIGHT).assume_offset(UtcOffset::UTC);
    ms_of(midnight) - DAY_SHIFT_MS
}

fn rfc3339(at: OffsetDateTime) -> String {
    let at = at.to_offset(UtcOffset::UTC);
    at.replace_nanosecond(0)
        .unwrap_or(at)
        .format(&Rfc3339)
        .unwrap_or_default()
}

/// ミリ秒まで書く(遅れの実測に使う時刻: 通知の at・注文の x-timing)。`2026-11-28T09:00:00.123Z`。
fn rfc3339_exact(ms: i64) -> String {
    let at = OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000))
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let base = rfc3339(at);
    format!("{}.{:03}Z", base.trim_end_matches('Z'), ms.rem_euclid(1000))
}

fn rfc3339_ms(ms: i64) -> String {
    rfc3339(
        OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000))
            .unwrap_or(OffsetDateTime::UNIX_EPOCH),
    )
}

impl Provider {
    /// 宣言。公開の部分に、口座の部分が入った版では、キーが渡されている時だけ口座・注文の機能を足す。
    fn spec(&self) -> Value {
        #[allow(unused_mut)]
        let mut spec = base_spec();
        #[cfg(feature = "account")]
        if self.has_credentials() {
            account::extend_spec(&mut spec);
        }
        spec
    }
}

/// 公開の部分の宣言(口座の部分が入った版は、これに足す)。
fn base_spec() -> Value {
    let first = rfc3339_ms(day_start(FIRST_DAY));
    let condition = [
        "GMOコインでの取引のための研究・バックテストに限る",
        "本人以外に表示・共有・配布しない",
    ];
    json!({
        "provider": {"name": NAME, "version": VERSION},
        "protocol": {"min": "0.2", "max": "0.2"},
        "kind": "external",
        "execution": "API",
        "connection": {"always_on": false,
            "x-note": "履歴は公開 API を要求のたびに呼ぶ。market.quote が購読されている間だけ、GMO の公開 WebSocket につなぎ続ける。キーは要らない(0.7.0)。断られた購読は間をあけて頼み直す(0.6.6)。口座の読み取りと注文はこの版には無い"},
        "limits": {"rate_limit": "1/s",
            "x-note": "GMO の公開 API の回数の上限は文書に無い。このプロバイダは GMO への要求を --gap-ms(既定1000)に1回までに抑える。market.history 1回で BID と ASK の2要求を使う"},
        "features": {
            "events": {"topics": ["market.quote"], "x-note": "market.quote だけ(0.3.0)。購読されたら GMO の WebSocket につなぐ。約定の通知(Private WebSocket)はまだ無い"}
        },
        "markets": {
            "FX": {
                "market.snapshot": {"access": "GRANTED", "max_keys": SYMBOLS.len(), "rate_limit": "1/s",
                    "x-note": "GMO の /v1/ticker を1回呼び、最新の BID・ASK と GMO の時刻を返す(0.2.0)。保存しない。形は provider.md §4.4 の予約に沿わせた仮のもの: {quotes: [{symbol, bid, ask, t}], as_of}"},
                "market.subscribe": {"access": "GRANTED",
                    "kinds": {"quote": {"access": "GRANTED", "throttle_ms": 0}},
                    "x-note": "GMO の公開 WebSocket の ticker を受け、1件ずつ通知 market.quote {symbol, bid, ask, t} にする(0.3.0。間引かない)。切れたら epoch を新しくして、つなぎ直す(通知 session の層3)。保存しない"},
                "market.history": {
                    "access": "GRANTED", "rate_limit": "1/s",
                    "datasets": [{
                        "id": DATASET, "shape": "bar", "class": "FX", "symbols": SYMBOLS,
                        "granularity": {"MIN1": {"from": first, "max_span_s": 86400}},
                        "sides": ["BID", "ASK"], "fields": [],
                        "access": "GRANTED", "rate_limit": "1/s",
                        "x-first_day": {"EUR_GBP": rfc3339_ms(day_start(first_day("EUR_GBP")))},
                        "x-note": "GMO の1日(日本時間 6:00 区切り)ずつ返し、x-first_day の通貨ペアはその時刻より前を GMO に頼まず空で返す。続きは next_from。BID と ASK の両方がある分だけ行にする。出来高は無い。final_through は今の分の始まりの --final-lag-s(既定300秒)前(GMO に載るまでの遅れの余白)。0 なら今の分の始まり(直前に終わった足は、次の足が載っていて読み直しても同じときだけ。違えば1分前に下げ x-recheck で知らせる)"
                    }]
                }
            }
        },
        "terms": {
            "compute_ok": {"value": "CONDITIONAL", "conditions": condition},
            "storable": {"value": "CONDITIONAL", "conditions": condition},
            "retention_days": null,
            "derived_storable": {
                "aggregate_bars": {"value": "CONDITIONAL", "conditions": condition},
                "statistics": {"value": "CONDITIONAL", "conditions": condition}
            },
            "delete_on_cancel": "UNKNOWN",
            "redistribute": "NO",
            "ai_use": {"value": "CONDITIONAL", "conditions": condition},
            "source": [
                {"clause": "第14条第1項第15号(取得した情報を、承諾なく本サービス利用以外の目的で利用・開示・漏えいすることの禁止)",
                 "document": "GMOコイン サービス基本約款", "version": "2027-01-23 改定の附則を含む版", "read_on": "2026-12-28",
                 "read_by": "Claude(公式の PDF から取得ツールが抜き出した文。紙面との目視は未)", "level": "TEXT", "basis": "READER_INFERENCE",
                 "note": "本サービスは第1条(個別約款が優先)。保存・分析・AI・派生物・解約時の扱いを定めた条項は無い。公開 API も約款の API の定義に入りうる。口座の無い人の取得が「本サービスにより取得した情報」に当たるかは、文だけでは言い切れない(推測。GMO は個別の判断を示さず、約款に従い利用者が判断すると答えている)"},
                {"clause": "第20条(お客様への許諾)・第21条第3項(API の商業利用・第三者への販売や許諾・解析・改ざん・機能の変更・再配信などの禁止)",
                 "document": "GMOコイン 外国為替FX取引約款", "version": "2025-02-08", "read_on": "2026-12-28",
                 "read_by": "Claude(公式の PDF から取得ツールが抜き出した文。紙面との目視は未)", "level": "TEXT", "basis": "QUOTE",
                 "note": "API の定義(第8条第2項)は「当社が提供するＡＰＩ」で、公開と私的の区別は取れた文に無い。許諾の相手は「お客様」なので、口座の無い人の利用が許諾の内側か・「解析」がバックテストに及ぶかは、文だけでは言い切れない。キーを要らなくしたことは、GMO が許可・公認したという意味ではない"}
            ]
        }
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = match parse_args(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("gmo-fx: {e}");
            exit(2);
        }
    };
    let http = Box::new(gmo::UreqHttp::new(Duration::from_secs(15)));
    let provider = Provider::new(
        Client::new(http, &cfg.base, cfg.gap),
        Arc::new(ws::Emitter::new(
            Box::new(std::io::stdout()),
            OffsetDateTime::now_utc().unix_timestamp().max(0) as u64,
            // ms まで(QRP が、送ってから受け取るまでの遅れを測る。0.6.0)。
            Box::new(|| rfc3339_exact(ms_of(OffsetDateTime::now_utc()))),
        )),
        Arc::new(ws::Streamer::new(&cfg.ws_url)),
        cfg.final_lag_ms,
        Box::new(OffsetDateTime::now_utc),
    );
    eprintln!(
        "gmo-fx: 起動({MODE}、要求の間隔 {} ms、確定の遅れ {} 秒)",
        cfg.gap.as_millis(),
        cfg.final_lag_ms / 1000
    );
    serve(&provider, std::io::stdin().lock());
}

/// 要求を受け持つ道。口座・注文は履歴の取り込み(1秒おきに数回、数秒かかる)の後ろで待たないよう、
/// 別の道で1件ずつ順に処理する(0.6.3)。注文どうしの順番は道の中で保たれる。
#[derive(Debug, PartialEq)]
#[cfg_attr(not(feature = "account"), allow(dead_code))]
enum Lane {
    /// hello・spec・ping・shutdown。読んだ場でこたえる。
    Control,
    /// 口座の部分のメソッド(口座の部分が入った版だけ)。履歴の後ろで待たせない。
    Trade,
    /// market.*・subscribe・unsubscribe(と、知らないメソッド)。
    Data,
}

fn lane_of(method: Option<&str>) -> Lane {
    match method {
        Some("hello" | "spec" | "ping" | "shutdown") => Lane::Control,
        #[cfg(feature = "account")]
        Some(m) if account::is_trade(m) => Lane::Trade,
        _ => Lane::Data,
    }
}

/// 1行1要求を読み、道ごとのスレッドへ渡す。shutdown と入力の終わりでは、渡した要求を
/// 処理し終えてから閉じる(shutdown の答えはその後に書く)。
fn serve(provider: &Provider, input: impl BufRead) {
    std::thread::scope(|scope| {
        let (trade, trade_rx) = std::sync::mpsc::channel::<String>();
        let (data, data_rx) = std::sync::mpsc::channel::<String>();
        let trading = scope.spawn(move || {
            for line in trade_rx {
                provider.handle(&line);
            }
        });
        let reading = scope.spawn(move || {
            for line in data_rx {
                provider.handle(&line);
            }
        });
        let mut shutdown = None;
        for line in input.lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            let method = serde_json::from_str::<Value>(&line)
                .ok()
                .and_then(|v| v["method"].as_str().map(str::to_owned));
            if method.as_deref() == Some("shutdown") {
                shutdown = Some(line);
                break;
            }
            let lane = lane_of(method.as_deref());
            let sent = match lane {
                Lane::Control => {
                    provider.handle(&line);
                    Ok(())
                }
                Lane::Trade => trade.send(line),
                Lane::Data => data.send(line),
            };
            if sent.is_err() {
                break;
            }
        }
        drop(trade);
        drop(data);
        let _ = trading.join();
        let _ = reading.join();
        if let Some(line) = shutdown {
            provider.handle(&line);
        }
    });
}
