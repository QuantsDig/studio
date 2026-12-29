//! GMOコインの暗号資産の公開 API から、約定の1分足の履歴を返すプロバイダ(Provider Spec 0.2)。
//!
//! - **キーは要らない**(0.4.0)。値を取るのは公開 API(`/public/…`)と公開 WebSocket だけで、認証の見出しも私的 API の道も、このプロバイダのコードに無い。口座の読み取り・注文・資産の照会は持たない。
//! - 購読(0.2.0): 公開 WebSocket の約定(`trades`)を通知 `market.ticks`、最新レート(`ticker`)を
//!   通知 `market.quote` にする(ws.rs)。値は保存しない。
//! - `market.history` は GMO の1日(日本時間 6:00 区切り)ずつ、約定の4本値と出来高を返す。
//! - 毎週土曜の定期メンテナンス(日本時間 9:00〜11:00)の分は、GMO の答えにあっても行を作らない。
//! - GMO への要求は既定で1秒に1回まで(`--gap-ms`、1000 未満は受け付けない)。

mod gmo;
#[cfg(test)]
mod tests;
mod ws;

use gmo::{Client, FetchError};
use serde_json::{Value, json};
use std::io::BufRead;
use std::process::exit;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;
use time::format_description::well_known::Rfc3339;
use time::{Date, OffsetDateTime, Time, UtcOffset, Weekday};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const NAME: &str = "gmo-coin";
const DATASET: &str = "crypto.m1";
const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 86_400_000;
/// 終わった分の足が GMO の答えに載るまでの遅れを見込む幅の既定(`--final-lag-s` で替える)。
/// これより新しい足は確定に数えない。QRP は final_through から続きを頼むので、遅れて載る足を
/// 取りこぼさないための余白。
const FINAL_LAG_MS: i64 = 5 * MINUTE_MS;
/// GMO の1日の始まりは日本時間 6:00 = UTC 21:00(前日)。UTC の時刻に3時間足すと GMO の日付になる。
const DAY_SHIFT_MS: i64 = 3 * HOUR_MS;
/// 1分足を取れる最初の GMO の日(API 文書: 1時間以下の足の date は 20210415 以降)。
const FIRST_DAY: Date = time::macros::date!(2021 - 04 - 15);
/// レバレッジ取引の銘柄のうち、QRP の暗号資産の銘柄の表(qrp_data::CRYPTO_SYMBOLS)にあるもの。
/// 現物は `BTC` のように `_JPY` が付かない(API 文書の銘柄の表)。
const SYMBOLS: [&str; 3] = ["BTC_JPY", "ETH_JPY", "XRP_JPY"];
/// 定期メンテナンス: 毎週土曜の日本時間 9:00〜11:00 = UTC の土曜 0:00〜2:00(サポートの FAQ)。
const MAINTENANCE_UTC_HOURS: std::ops::Range<i64> = 0..2;

struct Config {
    gap: Duration,
    base: String,
    ws_url: String,
    final_lag_ms: i64,
}

fn parse_args(args: &[String]) -> Result<Config, String> {
    let mut cfg = Config {
        gap: Duration::from_millis(1000),
        base: gmo::BASE_URL.to_string(),
        ws_url: ws::WS_URL.to_string(),
        final_lag_ms: FINAL_LAG_MS,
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
            // 確定に数える足の遅れ(秒)。60 の倍数で 60〜600。
            "--final-lag-s" => {
                let lag: i64 = value()?
                    .parse()
                    .map_err(|_| "--final-lag-s は整数".to_string())?;
                if !(60..=600).contains(&lag) || lag % 60 != 0 {
                    return Err("--final-lag-s は 60 の倍数で 60〜600".into());
                }
                cfg.final_lag_ms = lag * 1000;
            }
            // 試験用(偽のサーバー)。宣言ファイルには書かない。
            "--base-url" => {
                let url = value()?;
                if !(url.starts_with("https://") || url.starts_with("http://127.0.0.1")) {
                    return Err("--base-url は https:// か http://127.0.0.1 だけ".into());
                }
                cfg.base = url;
            }
            // 試験用(偽の WebSocket)。宣言ファイルには書かない。
            "--ws-url" => {
                let url = value()?;
                if !(url.starts_with("wss://") || url.starts_with("ws://127.0.0.1")) {
                    return Err("--ws-url は wss:// か ws://127.0.0.1 だけ".into());
                }
                cfg.ws_url = url;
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
}

impl Fail {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Fail {
            code,
            message: message.into(),
        }
    }

    fn to_json(&self) -> Value {
        let retryable = matches!(self.code, "CONNECT" | "TIMEOUT" | "RATE_LIMITED");
        json!({"code": self.code, "message": self.message, "retryable": retryable, "needs_human": false})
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
            // メンテナンス中(ERR-5201 定期、ERR-5202 臨時)・混雑(ERR-5003)は、キーでなく時間の問題なのでやり直せる
            // (CONNECT)。0.3.x はキーの確かめがこの形で受けていた。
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
    stage: AtomicU8,
    final_lag_ms: i64,
    /// 応答と通知を書く口(同じ標準出力に混ざらないよう1つの鍵で書く)。
    emitter: Arc<ws::Emitter>,
    streamer: Arc<ws::Streamer>,
    /// 「今」。試験では固定する。
    clock: Box<dyn Fn() -> OffsetDateTime + Send + Sync>,
}

impl Provider {
    fn write(&self, v: &Value) {
        self.emitter.write(v);
    }

    /// 1行を処理して答えを書く。続けるなら真(shutdown で偽)。
    fn handle(&self, line: &str) -> bool {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            self.write(&json!({"id": null, "error": Fail::new("INVALID_PARAMS", "JSON ではありません").to_json()}));
            return true;
        };
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
        let result = match message["method"].as_str() {
            Some("hello") => self.hello(&params),
            Some("spec") => Ok(spec()),
            Some("ping") => Ok(json!({"at": rfc3339((self.clock)())})),
            Some("shutdown") => {
                self.write(&json!({"id": id, "result": {}}));
                return false;
            }
            Some("market.history") => self.history(&params),
            Some("subscribe") => self.subscribe(&params),
            // GMO の購読はつないでいる間は解かない(QRP は止めるときプロバイダごと止める)。
            Some("unsubscribe") => Ok(json!({})),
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
        // `secrets` が来ても(利用者が置いた古い宣言が鍵と秘密の2つの欄を持つ時)読まない・使わない。
        Ok(
            json!({"protocol": "0.2", "provider": {"name": NAME, "version": VERSION},
                  "epoch": self.emitter.epoch(), "now": rfc3339((self.clock)())}),
        )
    }

    fn history(&self, params: &Value) -> Result<Value, Fail> {
        if self.stage.load(Ordering::Relaxed) < 1 {
            return Err(Fail::new(
                "READ_ONLY_STAGE",
                "market.history は stage 1 以上で使えます",
            ));
        }
        if params["dataset"].as_str() != Some(DATASET)
            || params["granularity"].as_str() != Some("MIN1")
        {
            return Err(Fail::new(
                "NOT_SUPPORTED",
                format!("宣言しているのは dataset {DATASET} の MIN1 だけです"),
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
        let final_through = now_ms - now_ms.rem_euclid(MINUTE_MS) - self.final_lag_ms;
        let start = from.max(day_start(FIRST_DAY));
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
        let bars = self.client.minute_bars(symbol, &date)?;
        let mut maintenance = 0;
        let mut rows = Vec::new();
        for bar in bars {
            if !(start <= bar.t && bar.t < stop && bar.t.rem_euclid(MINUTE_MS) == 0) {
                continue;
            }
            if in_maintenance(bar.t) {
                maintenance += 1;
                continue;
            }
            rows.push(json!({"t": rfc3339_ms(bar.t), "trade": bar.trade, "volume": bar.volume}));
        }
        if maintenance > 0 {
            // 件数だけ(値は書かない)。
            eprintln!(
                "gmo-coin: {symbol} {date}: 定期メンテナンスの分の足 {maintenance} 本を除いた"
            );
            result["x-maintenance_dropped"] = json!(maintenance);
        }
        result["rows"] = Value::Array(rows);
        if stop < to {
            result["next_from"] = json!(rfc3339_ms(stop));
        }
        Ok(result)
    }
}

impl Provider {
    /// `subscribe`: `market.ticks`(約定)と `market.quote`(最新レート)を受ける。`keys` は銘柄、
    /// なければ宣言した全部。ほかのトピックは NOT_SUPPORTED。
    fn subscribe(&self, params: &Value) -> Result<Value, Fail> {
        let topics = params["topics"]
            .as_array()
            .ok_or_else(|| Fail::new("INVALID_PARAMS", "topics は配列"))?;
        let (mut granted, mut denied) = (Vec::new(), Vec::new());
        for t in topics {
            let topic = t["topic"].as_str().unwrap_or("");
            let channel = match topic {
                "market.ticks" => ws::TRADES,
                "market.quote" => ws::TICKER,
                _ => {
                    denied.push(json!({"topic": t.get("topic").cloned().unwrap_or_else(|| t.clone()), "reason": "NOT_SUPPORTED"}));
                    continue;
                }
            };
            if self.stage.load(Ordering::Relaxed) < 1 {
                denied.push(json!({"topic": topic, "reason": "READ_ONLY_STAGE"}));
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
            self.streamer.want(channel, &keys, &self.emitter);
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

fn at_of(ms: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)).unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

/// UTC のミリ秒が属する GMO の日(日本時間 6:00 から翌 6:00)。
fn gmo_day(ms: i64) -> Date {
    at_of(ms + DAY_SHIFT_MS).date()
}

/// GMO の日の始まり(UTC のミリ秒)= 前日の UTC 21:00。
fn day_start(day: Date) -> i64 {
    let midnight = day.with_time(Time::MIDNIGHT).assume_offset(UtcOffset::UTC);
    ms_of(midnight) - DAY_SHIFT_MS
}

/// 始まりが毎週土曜の定期メンテナンス(日本時間 9:00〜11:00)の中にある足か。
fn in_maintenance(ms: i64) -> bool {
    let at = at_of(ms);
    at.weekday() == Weekday::Saturday
        && MAINTENANCE_UTC_HOURS.contains(&(ms.rem_euclid(DAY_MS) / HOUR_MS))
}

fn rfc3339(at: OffsetDateTime) -> String {
    let at = at.to_offset(UtcOffset::UTC);
    at.replace_nanosecond(0)
        .unwrap_or(at)
        .format(&Rfc3339)
        .unwrap_or_default()
}

fn rfc3339_ms(ms: i64) -> String {
    rfc3339(at_of(ms))
}

/// ミリ秒まで書く RFC 3339(通知の `at`)。
fn rfc3339_exact(ms: i64) -> String {
    let base = rfc3339(at_of(ms));
    format!("{}.{:03}Z", base.trim_end_matches('Z'), ms.rem_euclid(1000))
}

fn spec() -> Value {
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
            "x-note": "履歴は公開 API(klines)を要求のたびに呼ぶ。購読されたら公開 WebSocket につなぎ続ける。キーは要らない・使わない(0.4.0。hello で秘密の値が渡されても読まない)。口座の読み取り・注文・資産の照会は持たない"},
        "limits": {"rate_limit": "1/s",
            "x-note": "GMO の公開 REST の回数の上限は文書に無い。このプロバイダは GMO への要求を --gap-ms(既定1000)に1回までに抑える。market.history 1回で1要求。WebSocket の subscribe は API 文書のとおり同じ IP から1秒に1回まで(1.1秒おきに送る)"},
        "features": {
            "events": {"topics": ["market.ticks", "market.quote"], "x-note": "購読されたら GMO の公開 WebSocket につなぐ。切れたら epoch を新しくして、つなぎ直す(通知 session の層3)"}
        },
        "markets": {
            "CRYPTO": {
                "market.subscribe": {"access": "GRANTED",
                    "kinds": {"ticks": {"access": "GRANTED", "throttle_ms": 0},
                              "quote": {"access": "GRANTED", "throttle_ms": 0}},
                    "x-note": "公開 WebSocket の trades を1件ずつ通知 market.ticks {symbol, price, side, size, t}(side は取った側〔taker〕、t は約定日時)に、ticker を通知 market.quote {symbol, bid, ask, t, x-last} にする(間引かない)。ticker の t は API 文書で「約定時のタイムスタンプ」で、気配が変わった時刻ではない(x-t_is: LAST_TRADE)。GMO は約定の番号を出さないので、つなぎ直しの前後の重複・抜けは見分けられない(epoch の変化で欠けがあり得ると知らせる)。保存しない"},
                "market.history": {
                    "access": "GRANTED", "rate_limit": "1/s",
                    "datasets": [{
                        "id": DATASET, "shape": "bar", "class": "CRYPTO", "symbols": SYMBOLS,
                        "granularity": {"MIN1": {"from": first, "max_span_s": 86400}},
                        "sides": ["TRADE"], "fields": ["volume"],
                        "access": "GRANTED", "rate_limit": "1/s",
                        "x-note": "レバレッジ取引の銘柄(BTC_JPY・ETH_JPY・XRP_JPY)の約定の1分足。GMO の1日(日本時間 6:00 区切り)ずつ返し、続きは next_from。毎週土曜の日本時間 9:00〜11:00(定期メンテナンス)に始まる足は行を作らない(除いた本数は x-maintenance_dropped)。臨時のメンテナンスは見分けない。final_through は今の分の始まりの --final-lag-s(既定300秒)前"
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
                {"clause": "第25条(利用権の譲渡・再許諾不可)・第26条第3項(商業利用・第三者への利用許諾・解析・再配信などの制限)",
                 "document": "GMOコイン 取引所サービス約款", "version": "2026-11-14", "read_on": "2026-12-28",
                 "read_by": "Claude(版つきの公式 PDF を取得ツールで読んだ文)と、別の Claude(dot)の公式 PDF 本文の確認。人の目での紙面との照合は未", "level": "TEXT", "basis": "READER_INFERENCE",
                 "note": "Public 情報の取得は、第2条(3)(取引所サービスの定義が「板情報・銘柄一覧等のパブリック情報の取得」を含む)と第3条第12項(「取引所ＡＰＩ」の定義が同じ列挙を含む)の両方にある。取引所サービスの利用には口座の開設が要る(第5条第1項)。口座の無い人の Public への適用は未確定で、「解析」がバックテストに及ぶかも文だけでは言い切れない。保存・AI・派生物・解約時の扱いを定めた条項は読んだ範囲に無い"},
                {"clause": "第14条第1項第15号(当社の承諾なく、本サービスにより取得した情報を本サービス利用以外の目的で利用し、第三者に開示・漏洩する行為の禁止)",
                 "document": "GMOコイン サービス基本約款", "version": "2027-01-23 改定の附則を含む版", "read_on": "2026-12-28",
                 "read_by": "Claude(公式の PDF から取得ツールが抜き出した文。紙面との目視は未)", "level": "TEXT", "basis": "READER_INFERENCE",
                 "note": "個別約款が優先(第1条第2項)。口座の無い人の取得が「本サービスにより取得した情報」に当たるかは、文だけでは言い切れない。第22条第2項は停止・解約などの事由の列挙とだけ取れ、過大なアクセスの文言は未確認。このプロバイダは1秒に1要求までにする"}
            ]
        }
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = match parse_args(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("gmo-coin: {e}");
            exit(2);
        }
    };
    let http = Box::new(gmo::UreqHttp::new(Duration::from_secs(15)));
    let provider = Provider {
        client: Client::new(http, &cfg.base, cfg.gap),
        stage: AtomicU8::new(0),
        final_lag_ms: cfg.final_lag_ms,
        emitter: Arc::new(ws::Emitter::new(
            Box::new(std::io::stdout()),
            OffsetDateTime::now_utc().unix_timestamp().max(0) as u64,
            // ms まで(QRP が、送ってから受け取るまでの遅れを測る)。
            Box::new(|| rfc3339_exact(ms_of(OffsetDateTime::now_utc()))),
        )),
        streamer: Arc::new(ws::Streamer::new(&cfg.ws_url)),
        clock: Box::new(OffsetDateTime::now_utc),
    };
    eprintln!(
        "gmo-coin: 起動(値は公開 API だけから。キーは使わない。要求の間隔 {} ms、確定の遅れ {} 秒)",
        cfg.gap.as_millis(),
        cfg.final_lag_ms / 1000
    );
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if !provider.handle(&line) {
            break;
        }
    }
}
