//! GMOコインの外国為替FXの公開 API(`GET /public/v1/klines`・`GET /public/v1/ticker`)。認証は要らない。
//! この部分は公開 API の読み取りだけ(口座の部分は別の道〔`account` 機能〕で、この木には無い)。
//!
//! - 1分足は `date=YYYYMMDD` で1日ずつ。1日は日本時間 6:00 から翌 6:00(UTC では前日 21:00 から当日 21:00)。
//! - BID と ASK は別の要求(`priceType`)。
//! - 呼ぶ間隔は `Pacer` で空ける(既定 1 秒。公開 API の回数の上限は文書に無いので控えめに)。

use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const BASE_URL: &str = "https://forex-api.coin.z.com/public";

/// HTTP の GET。試験では偽物に替える。この木の公開の版は、見出しも POST も持たない(`get` だけ)。
pub trait Http: Send + Sync {
    /// 成功なら (状態コード, 本文)。届かなかったときは Err(理由)。
    #[cfg(not(feature = "account"))]
    fn get(&self, url: &str) -> Result<(u16, String), String>;
    /// 口座の部分が入った版: 見出しつきの GET と、JSON の POST(やり直さない)。
    #[cfg(feature = "account")]
    fn get_with(&self, url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String>;
    #[cfg(feature = "account")]
    fn post_with(
        &self,
        url: &str,
        headers: &[(&str, String)],
        body: &str,
    ) -> Result<(u16, String), String>;
    #[cfg(feature = "account")]
    fn get(&self, url: &str) -> Result<(u16, String), String> {
        self.get_with(url, &[])
    }
}

pub struct UreqHttp {
    agent: ureq::Agent,
}

impl UreqHttp {
    pub fn new(timeout: Duration) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(timeout)
            .user_agent(concat!("qrp-provider-gmo-fx/", env!("CARGO_PKG_VERSION")))
            .build();
        UreqHttp { agent }
    }

    /// 状態コードが 4xx・5xx でも本文を返す(呼んだ側が読む)。届かなければ Err。
    fn answer(result: Result<ureq::Response, ureq::Error>) -> Result<(u16, String), String> {
        match result {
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

impl Http for UreqHttp {
    #[cfg(not(feature = "account"))]
    fn get(&self, url: &str) -> Result<(u16, String), String> {
        Self::answer(self.agent.get(url).call())
    }

    #[cfg(feature = "account")]
    fn get_with(&self, url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String> {
        let mut request = self.agent.get(url);
        for (name, value) in headers {
            request = request.set(name, value);
        }
        Self::answer(request.call())
    }

    #[cfg(feature = "account")]
    fn post_with(
        &self,
        url: &str,
        headers: &[(&str, String)],
        body: &str,
    ) -> Result<(u16, String), String> {
        let mut request = self.agent.post(url).set("Content-Type", "application/json");
        for (name, value) in headers {
            request = request.set(name, value);
        }
        Self::answer(request.send_string(body))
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Bid,
    Ask,
}

impl Side {
    fn name(self) -> &'static str {
        match self {
            Side::Bid => "BID",
            Side::Ask => "ASK",
        }
    }
}

/// 1本の足: 始まりの時刻(UTC のミリ秒)と [始値, 高値, 安値, 終値](10進の文字列)。
pub type Bar = (i64, [String; 4]);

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
    pub(crate) http: Box<dyn Http>,
    base: String,
    pacer: Pacer,
    pub(crate) retries: u32,
    pub(crate) retry_base: Duration,
    /// 口座の部分の接続(口座の部分が入った版だけ)。
    #[cfg(feature = "account")]
    pub(crate) wire: crate::account::Wire,
}

impl Client {
    /// 公開の要求の間隔(口座の部分の確かめも同じ間隔で空ける)。
    #[cfg(feature = "account")]
    pub(crate) fn pacer(&self) -> &Pacer {
        &self.pacer
    }

    pub fn new(http: Box<dyn Http>, base: &str, gap: Duration) -> Self {
        Client {
            http,
            base: base.trim_end_matches('/').to_string(),
            pacer: Pacer::new(gap),
            retries: 3,
            retry_base: Duration::from_secs(2),
            #[cfg(feature = "account")]
            wire: crate::account::Wire::new(base, gap),
        }
    }

    #[cfg(test)]
    pub fn without_backoff(mut self) -> Self {
        self.retry_base = Duration::ZERO;
        self
    }

    /// `date`(YYYYMMDD、GMO の日)の1分足を片側だけ取る。行は時刻の昇順に並べ直す。
    pub fn minute_bars(
        &self,
        symbol: &str,
        side: Side,
        date: &str,
    ) -> Result<Vec<Bar>, FetchError> {
        let url = format!(
            "{}/v1/klines?symbol={symbol}&priceType={}&interval=1min&date={date}",
            self.base,
            side.name()
        );
        let (status, body) = self.get(&url)?;
        parse(status, &body)
    }

    /// 全ペアの最新レート(`GET /public/v1/ticker`、1要求)。保存はしない。
    pub fn ticker(&self) -> Result<Vec<Quote>, FetchError> {
        let (status, body) = self.get(&format!("{}/v1/ticker", self.base))?;
        parse_ticker(status, &body)
    }

    /// 間隔を空けて GET する。届かない・429・5xx は `retries` 回までやり直す。
    pub(crate) fn get(&self, url: &str) -> Result<(u16, String), FetchError> {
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

/// 1ペアの最新レート。値は10進の文字列のまま、時刻は GMO の文字列のまま。
#[derive(Debug, Clone, PartialEq)]
pub struct Quote {
    pub symbol: String,
    pub bid: String,
    pub ask: String,
    pub timestamp: String,
    pub status: String,
}

/// GMO の応答の `status` と `data` を読む(`status` が 0 でなければ `Refused`)。
pub(crate) fn data_of(status: u16, body: &str) -> Result<Value, FetchError> {
    let mut v: Value = serde_json::from_str(body)
        .map_err(|_| FetchError::BadAnswer(format!("HTTP {status}: JSON ではない本文")))?;
    if v["status"].as_i64() != Some(0) {
        let messages: Vec<String> = v["messages"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|m| {
                        format!(
                            "{} {}",
                            m["message_code"].as_str().unwrap_or("?"),
                            m["message_string"].as_str().unwrap_or("")
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        return Err(FetchError::Refused(format!(
            "HTTP {status}: {}",
            messages.join(" / ")
        )));
    }
    Ok(v["data"].take())
}

fn parse_ticker(status: u16, body: &str) -> Result<Vec<Quote>, FetchError> {
    let data = data_of(status, body)?;
    let Some(rows) = data.as_array() else {
        return Err(FetchError::BadAnswer("data が配列でない".into()));
    };
    let text = |r: &Value, key: &str| {
        r[key]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| FetchError::BadAnswer(format!("{key} が文字列でない")))
    };
    let decimal = |r: &Value, key: &str| {
        text(r, key).and_then(|s| {
            if is_decimal(&s) {
                Ok(s)
            } else {
                Err(FetchError::BadAnswer(format!("{key} が10進の文字列でない")))
            }
        })
    };
    rows.iter()
        .map(|r| {
            Ok(Quote {
                symbol: text(r, "symbol")?,
                bid: decimal(r, "bid")?,
                ask: decimal(r, "ask")?,
                timestamp: text(r, "timestamp")?,
                status: text(r, "status").unwrap_or_default(),
            })
        })
        .collect()
}

fn parse(status: u16, body: &str) -> Result<Vec<Bar>, FetchError> {
    let data = data_of(status, body)?;
    let Some(rows) = data.as_array() else {
        return Err(FetchError::BadAnswer("data が配列でない".into()));
    };
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let t = r["openTime"]
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .or_else(|| r["openTime"].as_i64())
            .ok_or_else(|| FetchError::BadAnswer("openTime が読めない".into()))?;
        let mut prices: [String; 4] = Default::default();
        for (slot, key) in prices.iter_mut().zip(["open", "high", "low", "close"]) {
            let text = r[key]
                .as_str()
                .filter(|s| is_decimal(s))
                .ok_or_else(|| FetchError::BadAnswer(format!("{key} が10進の文字列でない")))?;
            *slot = text.to_string();
        }
        out.push((t, prices));
    }
    out.sort_by_key(|b| b.0);
    out.dedup_by_key(|b| b.0);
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
