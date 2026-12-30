//! 偽の HTTP で、日の区切り・BID/ASK の結合・続き・欠け・失敗を確かめる。

use super::*;
use crate::gmo::Http;
use std::io::Write;
use std::sync::{Arc, Mutex};

type Route = (String, Vec<(u16, String)>);

/// URL の一部が合う最初の行の答えを順に返す(最後の1つは何度でも返す)。呼ばれた URL を残す。
#[derive(Default)]
pub(crate) struct Fake {
    routes: Mutex<Vec<Route>>,
    pub(crate) calls: Mutex<Vec<String>>,
    /// 見出し付きの呼び出しの見出しの名前と値(この木の公開の版は付けない=いつも空)。
    pub(crate) headers: Mutex<Vec<Vec<(String, String)>>>,
    /// POST の URL と本文(口座の部分が入った版だけ)。
    #[cfg(feature = "account")]
    pub(crate) posts: Mutex<Vec<(String, String)>>,
    /// この URL の一部への答えを、これだけ遅らせる。
    pub(crate) slow: Mutex<Vec<(String, std::time::Duration)>>,
}

impl Fake {
    /// この URL の一部への答えを、これだけにする(前の答えを捨てる)。
    #[cfg(feature = "account")]
    pub(crate) fn only(&self, part: &str, status: u16, body: String) {
        let mut routes = self.routes.lock().unwrap();
        routes.retain(|r| r.0 != part);
        routes.push((part.to_string(), vec![(status, body)]));
    }

    pub(crate) fn on(&self, part: &str, status: u16, body: String) {
        let mut routes = self.routes.lock().unwrap();
        if let Some(r) = routes.iter_mut().find(|r| r.0 == part) {
            r.1.push((status, body));
        } else {
            routes.push((part.to_string(), vec![(status, body)]));
        }
    }
}

pub(crate) struct Shared(pub(crate) Arc<Fake>);

impl Shared {
    /// 呼ばれた URL(と見出し)を残して、合う答えを返す。
    pub(crate) fn answer(
        &self,
        url: &str,
        headers: &[(&str, String)],
    ) -> Result<(u16, String), String> {
        self.0.calls.lock().unwrap().push(url.to_string());
        let wait = self
            .0
            .slow
            .lock()
            .unwrap()
            .iter()
            .find(|(part, _)| url.contains(part.as_str()))
            .map(|(_, d)| *d);
        if let Some(d) = wait {
            std::thread::sleep(d);
        }
        if !headers.is_empty() {
            let named = headers
                .iter()
                .map(|(n, v)| (n.to_string(), v.clone()))
                .collect();
            self.0.headers.lock().unwrap().push(named);
        }
        let mut routes = self.0.routes.lock().unwrap();
        let Some(r) = routes.iter_mut().find(|r| url.contains(&r.0)) else {
            return Err("connection refused".into());
        };
        Ok(if r.1.len() > 1 {
            r.1.remove(0)
        } else {
            r.1[0].clone()
        })
    }
}

#[cfg(not(feature = "account"))]
impl Http for Shared {
    fn get(&self, url: &str) -> Result<(u16, String), String> {
        self.answer(url, &[])
    }
}

#[cfg(feature = "account")]
impl Http for Shared {
    fn get_with(&self, url: &str, headers: &[(&str, String)]) -> Result<(u16, String), String> {
        self.answer(url, headers)
    }
    fn post_with(
        &self,
        url: &str,
        headers: &[(&str, String)],
        body: &str,
    ) -> Result<(u16, String), String> {
        self.0
            .posts
            .lock()
            .unwrap()
            .push((url.to_string(), body.to_string()));
        self.get_with(url, headers)
    }
}

#[derive(Clone, Default)]
pub(crate) struct Out(pub(crate) Arc<Mutex<Vec<u8>>>);

impl Write for Out {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) struct Rig {
    pub(crate) fake: Arc<Fake>,
    pub(crate) out: Out,
    pub(crate) p: Provider,
}

pub(crate) fn at(text: &str) -> OffsetDateTime {
    OffsetDateTime::parse(text, &Rfc3339).unwrap()
}

pub(crate) fn rig(now: &str) -> Rig {
    let fake = Arc::new(Fake::default());
    let out = Out::default();
    let now = at(now);
    let client = Client::new(
        Box::new(Shared(fake.clone())),
        "https://gmo.test/public",
        Duration::ZERO,
    )
    .without_backoff();
    let p = Provider::new(
        client,
        Arc::new(ws::Emitter::new(
            Box::new(out.clone()),
            7,
            Box::new(|| "2026-11-25T10:00:00Z".to_string()),
        )),
        Arc::new(ws::Streamer::new("ws://127.0.0.1:9")),
        FINAL_LAG_MS,
        Box::new(move || now),
    );
    Rig { fake, out, p }
}

impl Rig {
    pub(crate) fn call(&self, method: &str, params: Value) -> Value {
        self.out.0.lock().unwrap().clear();
        self.p
            .handle(&json!({"id": 1, "method": method, "params": params}).to_string());
        let text = String::from_utf8(self.out.0.lock().unwrap().clone()).unwrap();
        // 応答の1行(WebSocket のスレッドの通知が混ざっていてもよい)。
        text.lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .find(|v| v.get("id").is_some())
            .unwrap()
    }

    /// 読み取りの段(stage 1)で hello する。この木の公開の版は、キーを渡さない。
    #[cfg(not(feature = "account"))]
    pub(crate) fn ready(self) -> Self {
        let r = self.call(
            "hello",
            json!({"protocol": {"min": "0.1", "max": "0.2"}, "stage": 1}),
        );
        assert_eq!(r["result"]["protocol"], "0.2");
        self.fake.calls.lock().unwrap().clear();
        self.fake.headers.lock().unwrap().clear();
        self
    }

    /// 口座の API キーを渡して hello(私的 API は受け付ける)。確かめの呼び出しは記録から消す。
    #[cfg(feature = "account")]
    pub(crate) fn ready(self) -> Self {
        crate::account::tests::ready(self)
    }

    /// stage 2 で hello し直す(注文の段でも、この木の公開の版は注文を持たない)。
    #[cfg(not(feature = "account"))]
    fn at_stage_two(self) -> Self {
        self.p.stage.store(2, Ordering::Relaxed);
        self
    }

    pub(crate) fn history(&self, from: &str, to: &str) -> Value {
        self.call("market.history", json!({"dataset": "fx.m1", "symbol": "USD_JPY", "granularity": "MIN1", "from": from, "to": to}))
    }
}

pub(crate) fn ms(text: &str) -> i64 {
    ms_of(at(text))
}

/// GMO の答え。足は (始まりの時刻, 始値)。高値・安値・終値は始値から作る。
pub(crate) fn klines(bars: &[(&str, &str)]) -> String {
    let data: Vec<Value> = bars
        .iter()
        .map(|(t, o)| json!({"openTime": ms(t).to_string(), "open": o, "high": format!("{o}9"), "low": o, "close": o}))
        .collect();
    json!({"status": 0, "data": data, "responsetime": "2026-11-21T00:00:00.000Z"}).to_string()
}

#[test]
fn gmo_day_starts_at_6_jst() {
    // 日本時間 2026-11-20 06:00 = UTC 11-19 21:00 から GMO の 11-20。
    assert_eq!(
        gmo_day(ms("2026-11-19T20:59:00Z")).to_string(),
        "2026-11-19"
    );
    assert_eq!(
        gmo_day(ms("2026-11-19T21:00:00Z")).to_string(),
        "2026-11-20"
    );
    assert_eq!(
        gmo_day(ms("2026-11-20T20:59:00Z")).to_string(),
        "2026-11-20"
    );
    assert_eq!(
        rfc3339_ms(day_start(gmo_day(ms("2026-11-20T03:00:00Z")))),
        "2026-11-19T21:00:00Z"
    );
}

#[test]
fn hello_speaks_only_0_2_and_spec_declares_the_dataset() {
    let r = rig("2026-11-21T00:00:00Z");
    let e = r.call("hello", json!({"protocol": {"min": "0.1", "max": "0.1"}}));
    assert_eq!(e["error"]["code"], "PROTOCOL_MISMATCH");
    let s = r.call("spec", json!({}))["result"].clone();
    let d = &s["markets"]["FX"]["market.history"]["datasets"][0];
    assert_eq!(d["id"], "fx.m1");
    assert_eq!(d["sides"], json!(["BID", "ASK"]));
    assert_eq!(d["granularity"]["MIN1"]["from"], "2023-10-27T21:00:00Z");
    assert_eq!(s["terms"]["storable"]["value"], "CONDITIONAL");
    assert_eq!(s["terms"]["redistribute"], "NO");
    assert_eq!(s["kind"], "external");
}

#[test]
fn history_needs_stage_1() {
    let r = rig("2026-11-21T00:00:00Z");
    r.call("hello", json!({"protocol": {"min": "0.2", "max": "0.2"}}));
    let e = r.history("2026-11-19T21:00:00Z", "2026-11-20T21:00:00Z");
    assert_eq!(e["error"]["code"], "READ_ONLY_STAGE");
    assert!(r.fake.calls.lock().unwrap().is_empty());
}

#[test]
fn joins_bid_and_ask_within_one_gmo_day_and_points_to_the_next() {
    let r = rig("2026-11-21T00:00:00Z").ready();
    r.fake.on(
        "priceType=BID",
        200,
        klines(&[
            ("2026-11-19T21:01:00Z", "154.300"),
            ("2026-11-19T21:00:00Z", "154.200"),
            ("2026-11-19T21:02:00Z", "154.400"),
        ]),
    );
    // ASK に 21:02 が無い → その分は行にしない。
    r.fake.on(
        "priceType=ASK",
        200,
        klines(&[
            ("2026-11-19T21:00:00Z", "154.203"),
            ("2026-11-19T21:01:00Z", "154.303"),
        ]),
    );
    let v = r.history("2026-11-19T21:00:00Z", "2026-11-21T21:00:00Z")["result"].clone();
    let rows = v["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["t"], "2026-11-19T21:00:00Z");
    assert_eq!(
        rows[0]["bid"],
        json!(["154.200", "154.2009", "154.200", "154.200"])
    );
    assert_eq!(rows[1]["ask"][3], "154.303");
    assert_eq!(v["next_from"], "2026-11-20T21:00:00Z");
    assert_eq!(v["final_through"], "2026-11-20T23:55:00Z"); // 今の分の5分前
    let calls = r.fake.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert!(
        calls[0].contains("symbol=USD_JPY")
            && calls[0].contains("interval=1min")
            && calls[0].contains("date=20261120")
    );
}

#[test]
fn rows_stay_inside_from_and_to() {
    let r = rig("2026-11-21T00:00:00Z").ready();
    let day = klines(&[
        ("2026-11-19T21:00:00Z", "1.1"),
        ("2026-11-19T22:00:00Z", "1.2"),
        ("2026-11-19T23:00:00Z", "1.3"),
    ]);
    r.fake.on("priceType=BID", 200, day.clone());
    r.fake.on("priceType=ASK", 200, day);
    let v = r.history("2026-11-19T22:00:00Z", "2026-11-19T23:00:00Z")["result"].clone();
    assert_eq!(v["rows"].as_array().unwrap().len(), 1);
    assert_eq!(v["rows"][0]["t"], "2026-11-19T22:00:00Z");
    assert!(v.get("next_from").is_none());
}

#[test]
fn before_the_first_day_is_skipped_and_the_future_is_not_asked() {
    let r = rig("2026-11-21T00:00:00Z").ready();
    let day = klines(&[("2023-10-27T21:00:00Z", "150.0")]);
    r.fake.on("priceType=BID", 200, day.clone());
    r.fake.on("priceType=ASK", 200, day);
    let v = r.history("2023-10-01T00:00:00Z", "2023-10-29T21:00:00Z")["result"].clone();
    assert_eq!(v["rows"][0]["t"], "2023-10-27T21:00:00Z");
    assert!(r.fake.calls.lock().unwrap()[0].contains("date=20231028"));
    let r = rig("2026-11-21T00:00:00Z").ready();
    let v = r.history("2026-11-22T00:00:00Z", "2026-11-23T00:00:00Z")["result"].clone();
    assert_eq!(v["rows"], json!([]));
    assert!(r.fake.calls.lock().unwrap().is_empty());
}

#[test]
fn bad_params_are_refused_without_calling_gmo() {
    let r = rig("2026-11-21T00:00:00Z").ready();
    assert_eq!(
        r.history("2026-11-20T00:00:30Z", "2026-11-20T01:00:00Z")["error"]["code"],
        "INVALID_PARAMS"
    );
    assert_eq!(
        r.history("2026-11-20T01:00:00Z", "2026-11-20T01:00:00Z")["error"]["code"],
        "INVALID_PARAMS"
    );
    let e = r.call("market.history", json!({"dataset": "fx.m1", "symbol": "TRY_JPY", "granularity": "MIN1",
                                              "from": "2026-11-20T00:00:00Z", "to": "2026-11-20T01:00:00Z"}));
    assert_eq!(e["error"]["code"], "INVALID_PARAMS");
    let e = r.call("market.history", json!({"dataset": "fx.m1", "symbol": "USD_JPY", "granularity": "DAY",
                                              "from": "2026-11-20T00:00:00Z", "to": "2026-11-20T01:00:00Z"}));
    assert_eq!(e["error"]["code"], "NOT_SUPPORTED");
    assert!(r.fake.calls.lock().unwrap().is_empty());
}

#[test]
fn rate_limit_and_server_errors_are_retried_then_reported() {
    let r = rig("2026-11-21T00:00:00Z").ready();
    let day = klines(&[("2026-11-19T21:00:00Z", "154.2")]);
    r.fake.on("priceType=BID", 429, String::new());
    r.fake.on("priceType=BID", 503, String::new());
    r.fake.on("priceType=BID", 200, day.clone());
    r.fake.on("priceType=ASK", 200, day);
    let v = r.history("2026-11-19T21:00:00Z", "2026-11-20T21:00:00Z");
    assert_eq!(v["result"]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(r.fake.calls.lock().unwrap().len(), 4);

    let r = rig("2026-11-21T00:00:00Z").ready();
    r.fake.on("priceType=BID", 429, String::new());
    let e = r.history("2026-11-19T21:00:00Z", "2026-11-20T21:00:00Z");
    assert_eq!(e["error"]["code"], "RATE_LIMITED");
    assert_eq!(e["error"]["retryable"], true);
    assert_eq!(r.fake.calls.lock().unwrap().len(), 4); // 1回 + やり直し3回
}

#[test]
fn gmo_refusals_and_bad_values_are_errors_not_rows() {
    let r = rig("2026-11-21T00:00:00Z").ready();
    r.fake.on("priceType=BID", 200, json!({"status": 5, "messages": [{"message_code": "ERR-5008", "message_string": "Invalid parameter"}]}).to_string());
    let e = r.history("2026-11-19T21:00:00Z", "2026-11-20T21:00:00Z");
    // メンテナンス・混雑(ERR-5201・5202・5003)はやり直せる CONNECT(only_maintenance… の試験)。ほかの断りは UNKNOWN。
    assert_eq!(e["error"]["code"], "UNKNOWN");
    assert!(e["error"]["message"].as_str().unwrap().contains("ERR-5008"));

    let r = rig("2026-11-21T00:00:00Z").ready();
    let bad = json!({"status": 0, "data": [{"openTime": ms("2026-11-19T21:00:00Z").to_string(), "open": "1e3", "high": "1", "low": "1", "close": "1"}]}).to_string();
    r.fake.on("priceType=BID", 200, bad);
    assert_eq!(
        r.history("2026-11-19T21:00:00Z", "2026-11-20T21:00:00Z")["error"]["code"],
        "INTERNAL"
    );
}

#[test]
fn a_pair_that_began_late_is_not_asked_before_its_first_day() {
    let r = rig("2026-11-21T00:00:00Z").ready();
    let pair = |from: &str, to: &str| {
        r.call("market.history", json!({"dataset": "fx.m1", "symbol": "EUR_GBP", "granularity": "MIN1", "from": from, "to": to}))["result"].clone()
    };
    // GMO の 2026-05-17 以前は 404。頼まずに空で返す。
    let v = pair("2023-10-27T21:00:00Z", "2023-10-28T21:00:00Z");
    assert_eq!(v["rows"], json!([]));
    assert!(r.fake.calls.lock().unwrap().is_empty());
    // 最初の日をまたぐ範囲は、最初の日(GMO の 05-18 = UTC 05-17 21:00)から頼む。
    let day = klines(&[("2026-05-17T21:00:00Z", "0.85")]);
    r.fake.on("priceType=BID", 200, day.clone());
    r.fake.on("priceType=ASK", 200, day);
    let v = pair("2026-05-10T00:00:00Z", "2026-05-18T21:00:00Z");
    assert_eq!(v["rows"][0]["t"], "2026-05-17T21:00:00Z");
    assert!(r.fake.calls.lock().unwrap()[0].contains("date=20260518"));
    assert_eq!(first_day("USD_JPY"), FIRST_DAY);
}

#[test]
fn empty_days_have_no_rows() {
    let r = rig("2026-11-24T00:00:00Z").ready();
    r.fake.on("priceType=BID", 200, klines(&[]));
    r.fake.on("priceType=ASK", 200, klines(&[]));
    // 土曜の朝から日曜(GMO の 11-22)。
    let v = r.history("2026-11-21T21:00:00Z", "2026-11-22T21:00:00Z")["result"].clone();
    assert_eq!(v["rows"], json!([]));
}

#[test]
fn other_methods_say_what_this_provider_does() {
    let r = rig("2026-11-21T00:00:00Z").ready();
    assert_eq!(
        r.call("nope", json!({}))["error"]["code"],
        "METHOD_NOT_FOUND"
    );
    let s = r.call("subscribe", json!({"topics": [{"topic": "market.depth"}]}));
    assert_eq!(s["result"]["denied"][0]["reason"], "NOT_SUPPORTED");
}

#[test]
fn decimal_check() {
    for ok in ["1", "154.321", "0.0001"] {
        assert!(gmo::is_decimal(ok), "{ok}");
    }
    for bad in ["", ".5", "5.", "-1", "1e3", "1.2.3", " 1"] {
        assert!(!gmo::is_decimal(bad), "{bad}");
    }
}

#[test]
fn args_keep_the_gap_at_one_second_or_more() {
    assert!(parse_args(&["--gap-ms".into(), "500".into()]).is_err());
    assert_eq!(
        parse_args(&["--gap-ms".into(), "1500".into()]).unwrap().gap,
        Duration::from_millis(1500)
    );
    assert!(parse_args(&["--base-url".into(), "http://example.com".into()]).is_err());
}

#[test]
fn args_take_the_final_lag_in_whole_minutes() {
    assert_eq!(parse_args(&[]).unwrap().final_lag_ms, 300_000);
    assert_eq!(
        parse_args(&["--final-lag-s".into(), "60".into()])
            .unwrap()
            .final_lag_ms,
        60_000
    );
    assert_eq!(
        parse_args(&["--final-lag-s".into(), "0".into()])
            .unwrap()
            .final_lag_ms,
        0
    );
    for bad in ["30", "90", "660", "x", "-60"] {
        assert!(
            parse_args(&["--final-lag-s".into(), bad.into()]).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn the_final_lag_moves_final_through() {
    let mut r = rig("2026-11-20T03:10:30Z").ready();
    r.p.final_lag_ms = 60_000;
    r.fake.on("priceType=BID", 200, klines(&[]));
    r.fake.on("priceType=ASK", 200, klines(&[]));
    let h = r.history("2026-11-20T03:00:00Z", "2026-11-20T04:00:00Z");
    assert_eq!(h["result"]["final_through"], "2026-11-20T03:09:00Z");
}

fn ticker(rows: &[(&str, &str, &str)]) -> String {
    let data: Vec<Value> = rows
        .iter()
        .map(|(s, b, a)| json!({"symbol": s, "bid": b, "ask": a, "timestamp": "2026-11-25T10:00:01.123456Z", "status": "OPEN"}))
        .collect();
    json!({"status": 0, "data": data, "responsetime": "2026-11-25T10:00:01.200Z"}).to_string()
}

#[test]
fn snapshot_reads_the_ticker_once_and_keeps_the_declared_pairs() {
    let r = rig("2026-11-25T10:00:02Z");
    assert_eq!(
        r.call("market.snapshot", json!({}))["error"]["code"],
        "READ_ONLY_STAGE"
    );
    let r = r.ready();
    r.fake.on(
        "/v1/ticker",
        200,
        ticker(&[
            ("USD_JPY", "155.123", "155.125"),
            ("ZAR_JPY", "8.1", "8.2"),
            ("EUR_JPY", "162.1", "162.12"),
        ]),
    );
    let all = r.call("market.snapshot", json!({}));
    let quotes = all["result"]["quotes"].as_array().unwrap();
    // ZAR_JPY は QRP の表に無いので返さない。
    assert_eq!(quotes.len(), 2, "{all}");
    assert_eq!(quotes[0]["symbol"], "USD_JPY");
    assert_eq!(quotes[0]["bid"], "155.123");
    assert_eq!(quotes[0]["ask"], "155.125");
    assert_eq!(quotes[0]["t"], "2026-11-25T10:00:01.123456Z");
    assert_eq!(all["result"]["as_of"], "2026-11-25T10:00:02Z");
    let one = r.call("market.snapshot", json!({"keys": ["EUR_JPY"]}));
    assert_eq!(one["result"]["quotes"].as_array().unwrap().len(), 1);
    assert_eq!(
        r.call("market.snapshot", json!({"keys": ["ZAR_JPY"]}))["error"]["code"],
        "INVALID_PARAMS"
    );
    assert_eq!(
        r.fake
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|u| u.ends_with("/v1/ticker"))
            .count(),
        2
    );
    let s = r.call("spec", json!({}))["result"].clone();
    assert_eq!(s["markets"]["FX"]["market.snapshot"]["access"], "GRANTED");
}

#[test]
fn a_bad_ticker_is_an_error() {
    let r = rig("2026-11-25T10:00:02Z").ready();
    r.fake
        .on("/v1/ticker", 200, ticker(&[("USD_JPY", "-1", "155")]));
    assert_eq!(
        r.call("market.snapshot", json!({}))["error"]["code"],
        "INTERNAL"
    );
}

#[test]
fn with_no_lag_the_bar_just_ended_is_final_only_when_the_next_has_begun_and_reads_the_same() {
    // 03:10:10 に、03:09 の足(03:10:00 に終わった)を確定に数えるか。
    let run = |bids: Vec<String>, asks: Vec<String>| {
        let mut r = rig("2026-11-20T03:10:10Z").ready();
        r.p.final_lag_ms = 0;
        for b in bids {
            r.fake.on("priceType=BID", 200, b);
        }
        for a in asks {
            r.fake.on("priceType=ASK", 200, a);
        }
        r.history("2026-11-20T03:00:00Z", "2026-11-20T04:00:00Z")["result"].clone()
    };
    let with_next = |v: &str| {
        klines(&[
            ("2026-11-20T03:08:00Z", "150.1"),
            ("2026-11-20T03:09:00Z", v),
            ("2026-11-20T03:10:00Z", "150.3"),
        ])
    };
    let same = run(
        vec![with_next("150.2"), with_next("150.2")],
        vec![with_next("150.2"), with_next("150.2")],
    );
    assert_eq!(same["final_through"], "2026-11-20T03:10:00Z");
    assert_eq!(same["x-recheck"], "same");
    let changed = run(
        vec![with_next("150.2"), with_next("150.25")],
        vec![with_next("150.2"), with_next("150.2")],
    );
    assert_eq!(changed["final_through"], "2026-11-20T03:09:00Z");
    assert_eq!(changed["x-recheck"], "changed");
    let without_next = klines(&[
        ("2026-11-20T03:08:00Z", "150.1"),
        ("2026-11-20T03:09:00Z", "150.2"),
    ]);
    let early = run(vec![without_next.clone()], vec![without_next]);
    assert_eq!(early["final_through"], "2026-11-20T03:09:00Z");
    assert_eq!(early["x-recheck"], "not_begun");
}

#[test]
fn a_ticker_message_becomes_a_quote_and_others_do_not() {
    let q = ws::quote_of(r#"{"symbol":"USD_JPY","ask":"155.125","bid":"155.123","timestamp":"2026-11-25T10:00:01.123Z","status":"OPEN"}"#).unwrap();
    assert_eq!(q["symbol"], "USD_JPY");
    assert_eq!(q["bid"], "155.123");
    assert_eq!(q["ask"], "155.125");
    assert_eq!(q["t"], "2026-11-25T10:00:01.123Z");
    assert!(ws::quote_of(r#"{"error":"ERR-5003 Request too many."}"#).is_none());
    assert!(ws::quote_of(r#"{"symbol":"USD_JPY","ask":"-1","bid":"1","timestamp":"x"}"#).is_none());
    assert!(ws::quote_of("not json").is_none());
}

#[test]
fn subscribe_grants_quotes_of_declared_pairs_only_from_stage_1() {
    let r = rig("2026-11-25T10:00:00Z");
    let before = r.call(
        "subscribe",
        json!({"topics": [{"topic": "market.quote", "keys": ["USD_JPY"]}]}),
    );
    assert_eq!(before["result"]["denied"][0]["reason"], "READ_ONLY_STAGE");
    let r = r.ready();
    let s = r.call(
        "subscribe",
        json!({"topics": [{"topic": "market.quote", "keys": ["USD_JPY", "ZAR_JPY"]}, {"topic": "orders"}]}),
    );
    assert_eq!(s["result"]["granted"][0]["keys"], json!(["USD_JPY"]));
    assert_eq!(s["result"]["denied"][0]["topic"], "orders");
    let none = r.call(
        "subscribe",
        json!({"topics": [{"topic": "market.quote", "keys": ["ZAR_JPY"]}]}),
    );
    assert_eq!(none["result"]["denied"][0]["reason"], "INVALID_PARAMS");
    let spec = r.call("spec", json!({}))["result"].clone();
    assert_eq!(
        spec["markets"]["FX"]["market.subscribe"]["kinds"]["quote"]["access"],
        "GRANTED"
    );
}

/// 手元の偽の WebSocket(GMO の形)へつなぎ、購読を送り、ticker を通知にし、切れたら epoch を進める。
#[test]
fn the_streamer_subscribes_and_turns_tickers_into_events() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        let asked = socket.read().unwrap().into_text().unwrap().to_string();
        for (bid, ask) in [("155.1", "155.2"), ("155.15", "155.25")] {
            let tick = json!({"symbol": "USD_JPY", "bid": bid, "ask": ask,
                "timestamp": "2026-11-25T10:00:01.000Z", "status": "OPEN"});
            socket
                .send(tungstenite::Message::text(tick.to_string()))
                .unwrap();
        }
        socket.close(None).unwrap();
        let _ = socket.flush();
        asked
    });
    let out = Out::default();
    let emitter = Arc::new(ws::Emitter::new(
        Box::new(out.clone()),
        7,
        Box::new(|| "2026-11-25T10:00:00Z".to_string()),
    ));
    let streamer = Arc::new(ws::Streamer::new(&format!("ws://127.0.0.1:{port}")));
    streamer.want(&["USD_JPY"], &emitter);
    let asked: Value = serde_json::from_str(&server.join().unwrap()).unwrap();
    assert_eq!(
        asked,
        json!({"command": "subscribe", "channel": "ticker", "symbol": "USD_JPY"})
    );
    // 切れたあとの通知(層3 DOWN)まで待つ。
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let lines = loop {
        let text = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        // 書きかけの最後の行(別のスレッドが書いている途中)は、次の回に読む。
        let lines: Vec<Value> = text
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        if lines.iter().any(|l| l["data"]["state"] == "DOWN")
            || std::time::Instant::now() > deadline
        {
            break lines;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let topics: Vec<&str> = lines.iter().map(|l| l["event"].as_str().unwrap()).collect();
    assert_eq!(
        topics,
        ["session", "market.quote", "market.quote", "session"]
    );
    assert_eq!(lines[0]["data"]["state"], "UP");
    assert_eq!(lines[1]["data"]["bid"], "155.1");
    assert_eq!(lines[2]["data"]["ask"], "155.25");
    assert_eq!(
        (lines[1]["epoch"].as_str(), lines[1]["seq"].as_u64()),
        (Some("e7"), Some(2))
    );
    // 切れたら epoch が進み、seq は1から。
    assert_eq!(
        (lines[3]["epoch"].as_str(), lines[3]["seq"].as_u64()),
        (Some("e8"), Some(1))
    );
}

/// 購読が断られたら(GMO の ERR-5003 など)、同じペアを間をあけて頼み直す。断られたまま
/// そのペアだけ ticker が来ない状態にしない。
#[test]
fn a_refused_subscription_is_asked_again() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        let first = socket.read().unwrap().into_text().unwrap().to_string();
        let refused = json!({"error": "ERR-5003 Request too many."});
        socket
            .send(tungstenite::Message::text(refused.to_string()))
            .unwrap();
        let asked_at = std::time::Instant::now();
        let second = socket.read().unwrap().into_text().unwrap().to_string();
        let waited = asked_at.elapsed();
        let tick = json!({"symbol": "USD_JPY", "bid": "155.1", "ask": "155.2",
            "timestamp": "2026-11-25T10:00:01.000Z", "status": "OPEN"});
        socket
            .send(tungstenite::Message::text(tick.to_string()))
            .unwrap();
        socket.close(None).unwrap();
        let _ = socket.flush();
        (first, second, waited)
    });
    let out = Out::default();
    let emitter = Arc::new(ws::Emitter::new(
        Box::new(out.clone()),
        1,
        Box::new(|| "2026-11-25T10:00:00Z".to_string()),
    ));
    let streamer = Arc::new(ws::Streamer::new(&format!("ws://127.0.0.1:{port}")));
    streamer.want(&["USD_JPY"], &emitter);
    let (first, second, waited) = server.join().unwrap();
    let ask = json!({"command": "subscribe", "channel": "ticker", "symbol": "USD_JPY"});
    assert_eq!(serde_json::from_str::<Value>(&first).unwrap(), ask);
    assert_eq!(serde_json::from_str::<Value>(&second).unwrap(), ask);
    // 断られたあとは、ふだんの間隔(1.1秒)の倍を空ける。
    assert!(waited >= Duration::from_millis(2_000), "{waited:?}");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let text = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        if text.contains("market.quote") {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no quote after asking again"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// 相手が何も送らずに黙ったら(TCP は開いたまま)、決めた長さで切れたものとして epoch を進める。
#[test]
fn a_silent_socket_is_given_up_and_reconnected() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (hold, held) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        let _ = socket.read();
        // 送りも閉じもせず、テストが終わるまで持っている。
        let _ = held.recv_timeout(Duration::from_secs(10));
        drop(socket);
    });
    let out = Out::default();
    let emitter = Arc::new(ws::Emitter::new(
        Box::new(out.clone()),
        1,
        Box::new(|| "2026-11-27T00:00:00Z".to_string()),
    ));
    let streamer = Arc::new(
        ws::Streamer::new(&format!("ws://127.0.0.1:{port}"))
            .with_silence_max(Duration::from_millis(1_200)),
    );
    streamer.want(&["USD_JPY"], &emitter);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let down = loop {
        let text = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        if let Some(l) = lines.iter().find(|l| l["data"]["state"] == "DOWN") {
            break Some(l.clone());
        }
        if std::time::Instant::now() > deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let _ = hold.send(());
    server.join().unwrap();
    let down = down.expect("a silent socket is given up");
    assert_eq!(down["epoch"], "e2");
    assert_eq!(down["data"]["reason"], "SOURCE_DISCONNECTED");
}

#[test]
fn times_for_measuring_delays_keep_milliseconds() {
    assert_eq!(
        super::rfc3339_exact(1_764_320_400_123),
        "2025-11-28T09:00:00.123Z"
    );
    assert_eq!(
        super::rfc3339_exact(1_764_320_400_005),
        "2025-11-28T09:00:00.005Z"
    );
}

/// 購読は頼まれた順に送る(名前の順ではない): つなぎ直しの後、QRP が先に頼んだ USD_JPY が最初に
/// 届くように(12 ペアを1秒に1つなので、名前の順では USD_JPY は 17 秒ほど後になっていた)。
#[test]
fn the_streamer_subscribes_in_the_order_asked() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        let mut asked = Vec::new();
        while asked.len() < 2 {
            if let tungstenite::Message::Text(t) = socket.read().unwrap() {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                asked.push(v["symbol"].as_str().unwrap().to_string());
            }
        }
        socket.close(None).unwrap();
        let _ = socket.flush();
        asked
    });
    let emitter = Arc::new(ws::Emitter::new(
        Box::new(Out::default()),
        1,
        Box::new(|| "2026-12-18T10:00:00Z".to_string()),
    ));
    let streamer = Arc::new(ws::Streamer::new(&format!("ws://127.0.0.1:{port}")));
    streamer.want(&["USD_JPY", "AUD_JPY"], &emitter);
    streamer.want(&["AUD_JPY", "USD_JPY"], &emitter);
    assert_eq!(server.join().unwrap(), ["USD_JPY", "AUD_JPY"]);
}

// ---- 公開の部分(キーを使わない)。口座の部分が入った版は、口座の試験(account/tests.rs)が受け持つ ----

/// 記録した全部の要求が公開 API(`/public`)で、見出しは1つも付いていない。
#[cfg(not(feature = "account"))]
fn assert_only_public(fake: &Fake) {
    let calls = fake.calls.lock().unwrap();
    assert!(!calls.is_empty(), "要求が1つも無い");
    for url in calls.iter() {
        assert!(url.contains("/public/"), "公開でない要求: {url}");
        assert!(!url.contains("/private"), "私的な要求: {url}");
    }
    assert!(fake.headers.lock().unwrap().is_empty(), "見出しが付いた");
}

/// キーなしで、履歴・最新レート・購読が成り、GMO への要求は公開 API だけ(私的な要求は0件、見出しは無い)。
#[cfg(not(feature = "account"))]
#[test]
fn without_a_key_the_public_data_is_fetched_and_nothing_private_is_asked() {
    let r = rig("2026-11-21T00:00:00Z");
    let h = r.call(
        "hello",
        json!({"protocol": {"min": "0.1", "max": "0.2"}, "stage": 1}),
    );
    assert_eq!(h["result"]["protocol"], "0.2");
    assert!(
        r.fake.calls.lock().unwrap().is_empty(),
        "hello は GMO を呼ばない"
    );
    r.fake.on(
        "/v1/klines",
        200,
        klines(&[("2026-11-19T21:00:00Z", "154.200")]),
    );
    r.fake.on(
        "/v1/ticker",
        200,
        ticker(&[("USD_JPY", "155.123", "155.125")]),
    );
    let v = r.history("2026-11-19T21:00:00Z", "2026-11-19T22:00:00Z");
    assert_eq!(v["result"]["rows"].as_array().unwrap().len(), 1, "{v}");
    let s = r.call("market.snapshot", json!({}));
    assert_eq!(s["result"]["quotes"].as_array().unwrap().len(), 1, "{s}");
    let sub = r.call(
        "subscribe",
        json!({"topics": [{"topic": "market.quote", "keys": ["USD_JPY"]}]}),
    );
    assert_eq!(
        sub["result"]["granted"][0]["topic"], "market.quote",
        "{sub}"
    );
    assert_only_public(&r.fake);
}

/// 古い宣言のまま api_key・api_secret が `hello` に渡されても、使わない(要求にも出ない)。
#[cfg(not(feature = "account"))]
#[test]
fn a_key_that_still_arrives_is_never_used() {
    let r = rig("2026-11-21T00:00:00Z");
    r.call(
        "hello",
        json!({"protocol": {"min": "0.2", "max": "0.2"}, "stage": 1,
               "secrets": {"api_key": "k-legacy-1", "api_secret": "s-legacy-1"}}),
    );
    assert!(r.fake.calls.lock().unwrap().is_empty());
    r.fake.on(
        "/v1/klines",
        200,
        klines(&[("2026-11-19T21:00:00Z", "154.200")]),
    );
    let v = r.history("2026-11-19T21:00:00Z", "2026-11-19T22:00:00Z");
    assert_eq!(v["result"]["rows"].as_array().unwrap().len(), 1, "{v}");
    assert_only_public(&r.fake);
    let seen = format!("{:?}", r.fake.calls.lock().unwrap());
    assert!(!seen.contains("legacy"), "{seen}");
}

/// 記録の道具が私的な要求に気づく(陽性対照。これが通らなければ上の「0件」は何も言っていない)。
#[cfg(not(feature = "account"))]
#[test]
#[should_panic(expected = "私的な要求")]
fn the_recorder_notices_a_private_request() {
    let fake = Arc::new(Fake::default());
    fake.on("/private/v1/x", 200, "{}".into());
    let _ = Shared(fake.clone()).get("https://gmo.test/public/../private/v1/x");
    assert_only_public(&fake);
}

/// この木の公開の版は、口座・注文のメソッドを持たず、宣言にも書かない。
#[cfg(not(feature = "account"))]
#[test]
fn the_public_build_has_no_account_or_order_methods() {
    let r = rig("2026-11-21T00:00:00Z").ready().at_stage_two();
    for m in [
        "accounts.list",
        "account.balance",
        "account.positions",
        "orders.list",
        "fills.list",
        "orders.place",
        "orders.cancel",
        "orders.amend",
    ] {
        let v = r.call(m, json!({}));
        assert_eq!(v["error"]["code"], "METHOD_NOT_FOUND", "{m}: {v}");
    }
    assert!(r.fake.calls.lock().unwrap().is_empty());
    let s = r.call("spec", json!({}))["result"].clone();
    let features: Vec<&String> = s["features"].as_object().unwrap().keys().collect();
    assert_eq!(features, ["events"], "{s}");
    assert_eq!(lane_of(Some("orders.place")), Lane::Data);
}

/// 公開の宣言: キーを求めず(params なし)、行き先の名前を持つ。
#[cfg(not(feature = "account"))]
#[test]
fn the_declaration_asks_for_no_key_and_names_its_host() {
    let text = include_str!("../provider.json");
    let v: Value = serde_json::from_str(text).unwrap();
    assert!(v.get("params").is_none(), "{v}");
    assert_eq!(v["hosts"], json!(["forex-api.coin.z.com"]));
    assert_eq!(v["name"], NAME);
    assert_eq!(v["version"], VERSION);
}

/// メンテナンス中(ERR-5201・5202)・混雑(ERR-5003)の答えは、やり直せる CONNECT。ほかの断りは UNKNOWN のまま。
#[test]
fn only_maintenance_and_congestion_are_retryable_refusals() {
    for (code, want, retry) in [
        ("ERR-5201", "CONNECT", true),
        ("ERR-5202", "CONNECT", true),
        ("ERR-5003", "CONNECT", true),
        ("ERR-5008", "UNKNOWN", false),
    ] {
        let r = rig("2026-12-19T00:00:00Z").ready();
        r.fake.on(
            "/v1/klines",
            200,
            json!({"status": 5, "messages": [{"message_code": code, "message_string": "x"}]})
                .to_string(),
        );
        let v = r.history("2026-12-18T00:00:00Z", "2026-12-18T01:00:00Z");
        assert_eq!(v["error"]["code"], want, "{code}: {v}");
        assert_eq!(v["error"]["retryable"], retry, "{code}: {v}");
        assert!(
            v["error"]["message"].as_str().unwrap().contains(code),
            "{v}"
        );
    }
}

#[test]
fn the_codes_that_wait_for_a_person_say_so() {
    // provider.md の「人の操作待ち」(retryable false・needs_human true)の標準の code。
    for code in ["AUTH_REQUIRED", "TRADE_LOCK", "TERMS_ACCEPT_REQUIRED"] {
        let e = Fail::new(code, "x").to_json();
        assert_eq!(e["needs_human"], true, "{code}");
        assert_eq!(e["retryable"], false, "{code}");
    }
    for code in ["BROKER_REJECTED", "CONNECT", "TIMEOUT", "ORDER_NOT_ALLOWED"] {
        assert_eq!(
            Fail::new(code, "x").to_json()["needs_human"],
            false,
            "{code}"
        );
    }
}

#[test]
fn a_refusal_can_carry_a_detail_and_the_code_is_read_as_before() {
    let plain = Fail::new("BROKER_REJECTED", "x").to_json();
    assert!(plain.get("detail").is_none(), "{plain}");
    let with = Fail::new("BROKER_REJECTED", "x")
        .with_detail(json!({"x-broker_code": "ERR-423", "x-class": "POSITION"}))
        .to_json();
    assert_eq!(with["detail"]["x-class"], "POSITION");
    assert_eq!(
        (with["code"].clone(), with["retryable"].clone()),
        (plain["code"].clone(), plain["retryable"].clone())
    );
}
