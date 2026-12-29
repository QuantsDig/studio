//! GMOコインの暗号資産の公開 API(`GET /public/v1/klines`)。値を取るのに認証は要らない(公式: Public API は認証が不要)。
//! このクライアントは、認証の見出しも私的 API の道も持たない(0.4.0 で、キーの確かめを外した)。
//!
//! - 1分足は `date=YYYYMMDD` で1日ずつ。1日は日本時間 6:00 から翌 6:00(UTC では前日 21:00 から当日 21:00)。
//! - 1回の答えは約定の4本値と出来高(`openTime,open,high,low,close,volume`)。
//! - 呼ぶ間隔は `Pacer` で空ける(1秒に1回まで。公開 API の回数の上限は文書に無いので控えめに)。

use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const BASE_URL: &str = "https://api.coin.z.com/public";

/// HTTP の GET。試験では偽物に替える。見出しは渡せない(認証の見出しを付ける道が型に無い)。
pub trait Http: Send + Sync {
    /// 成功なら (状態コード, 本文)。届かなかったときは Err(理由)。
    fn get(&self, url: &str) -> Result<(u16, String), String>;
}

pub struct UreqHttp {
    agent: ureq::Agent,
}

impl UreqHttp {
    pub fn new(timeout: Duration) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(timeout)
            .user_agent(concat!("qrp-provider-gmo-coin/", env!("CARGO_PKG_VERSION")))
            .build();
        UreqHttp { agent }
    }
}

impl Http for UreqHttp {
    fn get(&self, url: &str) -> Result<(u16, String), String> {
        match self.agent.get(url).call() {
            Ok(r) => {
                let status = r.status();
                r.into_string()
                    .map(|b| (status, b))
                    .map_err(|e| e.to_string())
            }
            Err(ureq::Error::Status(code, r)) => Ok((code, r.into_string().unwrap_or_default())),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// 要求の間隔を空ける。`wait` は前の要求から `gap` たつまで眠る。
pub struct Pacer {
    gap: Duration,
    last: Mutex<Option<Instant>>,
}

impl Pacer {
    pub fn new(gap: Duration) -> Self {
        Pacer {
            gap,
            last: Mutex::new(None),
        }
    }

    pub fn wait(&self) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = *last {
            let since = at.elapsed();
            if since < self.gap {
                std::thread::sleep(self.gap - since);
            }
        }
        *last = Some(Instant::now());
    }
}

/// 1本の約定の足: 始まりの時刻(UTC のミリ秒)、[始値, 高値, 安値, 終値]、出来高(どれも10進の文字列)。
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    pub t: i64,
    pub trade: [String; 4],
    pub volume: String,
}

#[derive(Debug, PartialEq)]
pub enum FetchError {
    /// 届かない・時間切れ・5xx が続いた。
    Unreachable(String),
    /// 429 が続いた。
    RateLimited(String),
    /// GMO が status≠0 を返した(引数の誤り・メンテナンスなど)。メッセージの番号と文をそのまま。
    Refused(String),
    /// 本文が読めない・値が10進でない。
    BadAnswer(String),
}

pub struct Client {
    http: Box<dyn Http>,
    base: String,
    pacer: Pacer,
    retries: u32,
    retry_base: Duration,
}

impl Client {
    pub fn new(http: Box<dyn Http>, base: &str, gap: Duration) -> Self {
        Client {
            http,
            base: base.trim_end_matches('/').to_string(),
            pacer: Pacer::new(gap),
            retries: 3,
            retry_base: Duration::from_secs(2),
        }
    }

    #[cfg(test)]
    pub fn without_backoff(mut self) -> Self {
        self.retry_base = Duration::ZERO;
        self
    }

    /// `date`(YYYYMMDD、GMO の日)の1分足。行は時刻の昇順に並べ直す。
    pub fn minute_bars(&self, symbol: &str, date: &str) -> Result<Vec<Bar>, FetchError> {
        let url = format!(
            "{}/v1/klines?symbol={symbol}&interval=1min&date={date}",
            self.base
        );
        let (status, body) = self.get(&url)?;
        parse(status, &body)
    }

    /// 間隔を空けて GET する。届かない・429・5xx は `retries` 回までやり直す。
    fn get(&self, url: &str) -> Result<(u16, String), FetchError> {
        let mut attempt = 0;
        loop {
            self.pacer.wait();
            let outcome = self.http.get(url);
            let retry = match &outcome {
                Err(e) => Some(FetchError::Unreachable(e.clone())),
                Ok((429, _)) => Some(FetchError::RateLimited("HTTP 429".into())),
                Ok((s, _)) if *s >= 500 => Some(FetchError::Unreachable(format!("HTTP {s}"))),
                Ok(_) => None,
            };
            match retry {
                Some(_) if attempt < self.retries => {
                    attempt += 1;
                    std::thread::sleep(self.retry_base * 2u32.pow(attempt - 1));
                }
                Some(e) => return Err(e),
                None => return Ok(outcome.unwrap_or_default()),
            }
        }
    }
}

/// 断りの番号と文を「 / 」でつなぐ(値は持たない)。
fn messages_of(v: &Value) -> String {
    v["messages"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|m| {
                    format!(
                        "{} {}",
                        m["message_code"].as_str().unwrap_or("?"),
                        m["message_string"].as_str().unwrap_or("")
                    )
                    .trim()
                    .to_string()
                })
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default()
}

/// GMO の応答の `status` と `data` を読む(`status` が 0 でなければ `Refused`)。
fn data_of(status: u16, body: &str) -> Result<Value, FetchError> {
    let mut v: Value = serde_json::from_str(body)
        .map_err(|_| FetchError::BadAnswer(format!("HTTP {status}: JSON ではない本文")))?;
    if v["status"].as_i64() != Some(0) {
        return Err(FetchError::Refused(format!(
            "HTTP {status}: {}",
            messages_of(&v)
        )));
    }
    Ok(v["data"].take())
}

fn parse(status: u16, body: &str) -> Result<Vec<Bar>, FetchError> {
    let data = data_of(status, body)?;
    let Some(rows) = data.as_array() else {
        return Err(FetchError::BadAnswer("data が配列でない".into()));
    };
    let decimal = |r: &Value, key: &str| {
        r[key]
            .as_str()
            .filter(|s| is_decimal(s))
            .map(str::to_string)
            .ok_or_else(|| FetchError::BadAnswer(format!("{key} が10進の文字列でない")))
    };
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let t = r["openTime"]
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .or_else(|| r["openTime"].as_i64())
            .ok_or_else(|| FetchError::BadAnswer("openTime が読めない".into()))?;
        out.push(Bar {
            t,
            trade: [
                decimal(r, "open")?,
                decimal(r, "high")?,
                decimal(r, "low")?,
                decimal(r, "close")?,
            ],
            volume: decimal(r, "volume")?,
        });
    }
    out.sort_by_key(|b| b.t);
    out.dedup_by_key(|b| b.t);
    Ok(out)
}

/// `123`・`123.456` の形だけ(符号・指数・空は認めない)。
pub fn is_decimal(s: &str) -> bool {
    let mut parts = s.splitn(2, '.');
    let int = parts.next().unwrap_or("");
    let frac = parts.next();
    !int.is_empty()
        && int.bytes().all(|b| b.is_ascii_digit())
        && frac.is_none_or(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit()))
}
