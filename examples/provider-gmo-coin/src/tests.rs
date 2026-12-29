//! 偽の HTTP で、日の区切り・メンテナンスの除外・続き・欠け・失敗と、キーも私的 API も使わないことを確かめる。

use super::*;
use crate::gmo::Http;
use std::io::Write;
use std::sync::Arc;
use std::sync::Mutex;

/// URL の一部が合う答えを返す。受けた要求(URL)を全部残す。見出しは渡せない(`Http::get` の型に無い)。
#[derive(Default)]
struct Fake {
    routes: Mutex<Vec<(String, u16, String)>>,
    /// 受けた要求の URL(公開・私的を分けず全部)。
    calls: Mutex<Vec<String>>,
}

impl Fake {
    fn on(&self, part: &str, status: u16, body: String) {
        self.routes
            .lock()
            .unwrap()
            .push((part.to_string(), status, body));
    }

    /// 受けた要求が全部、公開 API(`/public/`)で、私的 API(`/private/`)が0件であること。
    fn assert_only_public(&self) {
        let calls = self.calls.lock().unwrap();
        for url in calls.iter() {
            assert!(
                url.starts_with("http://127.0.0.1:1/public/"),
                "公開 API 以外への要求: {url}"
            );
            assert!(!url.contains("/private"), "私的 API への要求: {url}");
        }
    }
}

struct Shared(Arc<Fake>);

impl Http for Shared {
    fn get(&self, url: &str) -> Result<(u16, String), String> {
        self.0.calls.lock().unwrap().push(url.to_string());
        let routes = self.0.routes.lock().unwrap();
        routes
            .iter()
            .find(|r| url.contains(&r.0))
            .map(|r| (r.1, r.2.clone()))
            .ok_or_else(|| "connection refused".into())
    }
}

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn at(text: &str) -> OffsetDateTime {
    OffsetDateTime::parse(text, &Rfc3339).unwrap()
}

fn provider(fake: &Arc<Fake>, now: &str) -> (Provider, Sink) {
    let sink = Sink::default();
    let now = at(now);
    let p = Provider {
        client: Client::new(
            Box::new(Shared(fake.clone())),
            "http://127.0.0.1:1/public",
            Duration::ZERO,
        )
        .without_backoff(),
        stage: AtomicU8::new(0),
        final_lag_ms: FINAL_LAG_MS,
        emitter: Arc::new(ws::Emitter::new(
            Box::new(sink.clone()),
            1,
            Box::new(|| "2026-12-15T00:00:00.000Z".to_string()),
        )),
        streamer: Arc::new(ws::Streamer::new("ws://127.0.0.1:9")),
        clock: Box::new(move || now),
    };
    (p, sink)
}

fn call(p: &Provider, sink: &Sink, method: &str, params: Value) -> Value {
    sink.0.lock().unwrap().clear();
    p.handle(&json!({"id": 1, "method": method, "params": params}).to_string());
    let text = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
    serde_json::from_str(text.trim()).unwrap()
}

/// キーを渡さずに hello(0.4.0 の宣言はキーを求めない)。
fn hello(p: &Provider, sink: &Sink, stage: u8) -> Value {
    call(
        p,
        sink,
        "hello",
        json!({"protocol": {"min": "0.1", "max": "0.2"}, "stage": stage}),
    )
}

/// 利用者が置いた古い宣言(0.3.0 の `params` を持つ)の hello: エンジンは api_key・api_secret を渡してくる。
fn hello_with_legacy_secrets(p: &Provider, sink: &Sink, stage: u8) -> Value {
    call(
        p,
        sink,
        "hello",
        json!({"protocol": {"min": "0.1", "max": "0.2"}, "stage": stage,
               "secrets": {"api_key": "k-legacy-1", "api_secret": "s-legacy-1"}}),
    )
}

fn ms(text: &str) -> i64 {
    ms_of(at(text))
}

/// GMO の klines の答え(値は合成)。
fn klines(times: &[&str]) -> String {
    let data: Vec<Value> = times
        .iter()
        .map(|t| {
            json!({"openTime": ms(t).to_string(), "open": "100", "high": "101.5",
                   "low": "99.25", "close": "100.5", "volume": "0.0123"})
        })
        .collect();
    json!({"status": 0, "data": data, "responsetime": "2026-01-01T00:00:00.000Z"}).to_string()
}

fn history(symbol: &str, from: &str, to: &str) -> Value {
    json!({"dataset": DATASET, "symbol": symbol, "granularity": "MIN1", "from": from, "to": to})
}

#[test]
fn hello_answers_the_version_of_the_manifest_and_calls_nobody() {
    let fake = Arc::new(Fake::default());
    let (p, sink) = provider(&fake, "2026-12-10T00:00:00Z");
    let answer = hello(&p, &sink, 1);
    assert_eq!(answer["result"]["protocol"], "0.2");
    assert_eq!(answer["result"]["provider"]["name"], NAME);
    assert!(answer["result"]["epoch"].is_string());
    let manifest: Value = serde_json::from_str(include_str!("../provider.json")).unwrap();
    assert_eq!(answer["result"]["provider"]["version"], manifest["version"]);
    assert_eq!(manifest["name"], NAME);
    assert!(
        fake.calls.lock().unwrap().is_empty(),
        "hello は GMO を呼ばない"
    );
}

#[test]
fn the_declaration_asks_for_no_key_and_names_its_host() {
    let manifest: Value = serde_json::from_str(include_str!("../provider.json")).unwrap();
    assert!(
        manifest.get("params").is_none(),
        "キーの欄(params)を持たない宣言"
    );
    assert_eq!(manifest["hosts"], json!(["api.coin.z.com"]));
    let text = include_str!("../provider.json");
    assert!(!text.contains("secret"), "宣言に secret の語が無い");
}

/// QV 9.1・9.2: キーが無くても公開の取得が成功し、受けた要求は全部 `/public/`、私的 API は0件。
#[test]
fn without_a_key_the_public_data_is_fetched_and_nothing_private_is_asked() {
    let fake = Arc::new(Fake::default());
    let (p, sink) = provider(&fake, "2026-12-22T00:00:00Z");
    hello(&p, &sink, 1);
    fake.on(
        "/v1/klines?symbol=BTC_JPY",
        200,
        klines(&["2026-12-19T21:00:00Z"]),
    );
    let v = call(
        &p,
        &sink,
        "market.history",
        history("BTC_JPY", "2026-12-19T21:00:00Z", "2026-12-20T21:00:00Z"),
    );
    assert!(v.get("result").is_some(), "{v}");
    assert_eq!(v["result"]["rows"].as_array().unwrap().len(), 1);
    for topic in ["market.ticks", "market.quote"] {
        let s = call(
            &p,
            &sink,
            "subscribe",
            json!({"topics": [{"topic": topic, "keys": ["BTC_JPY"]}]}),
        );
        assert_eq!(s["result"]["granted"][0]["topic"], topic, "{s}");
        assert!(s["result"]["denied"].as_array().unwrap().is_empty());
    }
    assert!(!fake.calls.lock().unwrap().is_empty());
    fake.assert_only_public();
}

/// QV 9.2: 古い宣言のまま api_key・api_secret が渡されても、使わない(私的 API 0件・値が要求に出ない)。
#[test]
fn a_key_that_still_arrives_is_never_used() {
    let fake = Arc::new(Fake::default());
    let (p, sink) = provider(&fake, "2026-12-22T00:00:00Z");
    fake.on(
        "/v1/klines?symbol=BTC_JPY",
        200,
        klines(&["2026-12-19T21:00:00Z"]),
    );
    let h = hello_with_legacy_secrets(&p, &sink, 1);
    assert!(h.get("result").is_some(), "{h}");
    assert!(
        fake.calls.lock().unwrap().is_empty(),
        "hello は GMO を呼ばない"
    );
    for _ in 0..2 {
        let v = call(
            &p,
            &sink,
            "market.history",
            history("BTC_JPY", "2026-12-19T21:00:00Z", "2026-12-20T21:00:00Z"),
        );
        assert!(v.get("result").is_some(), "{v}");
    }
    call(
        &p,
        &sink,
        "subscribe",
        json!({"topics": [{"topic": "market.quote", "keys": ["BTC_JPY"]}]}),
    );
    fake.assert_only_public();
    for url in fake.calls.lock().unwrap().iter() {
        assert!(
            !url.contains("k-legacy-1") && !url.contains("s-legacy-1"),
            "{url}"
        );
    }
}

/// 記録の道具そのものの確かめ(陽性対照): 私的 API への要求が1件あれば `assert_only_public` は落ちる。
#[test]
#[should_panic(expected = "公開 API 以外への要求")]
fn the_recorder_notices_a_private_request() {
    let fake = Fake::default();
    fake.calls
        .lock()
        .unwrap()
        .push("http://127.0.0.1:1/private/v1/account/assets".into());
    fake.assert_only_public();
}

/// 回数の制限は変えていない: 要求の間隔の既定は1秒、1000 ミリ秒未満は断る(公式の Public REST に上限の記載は無い)。
#[test]
fn the_default_gap_is_one_second_and_the_public_data_has_no_other_door() {
    assert_eq!(parse_args(&[]).unwrap().gap, Duration::from_millis(1000));
    assert!(parse_args(&["--gap-ms".into(), "999".into()]).is_err());
}

/// 取りに行く口は、klines の1つだけ(ほかの道を足したら、ここで気づく)。
#[test]
fn the_only_door_asked_by_the_history_is_klines() {
    let fake = Arc::new(Fake::default());
    let (p, sink) = provider(&fake, "2026-12-22T00:00:00Z");
    hello(&p, &sink, 1);
    fake.on("/v1/klines", 200, klines(&["2026-12-19T21:00:00Z"]));
    call(
        &p,
        &sink,
        "market.history",
        history("ETH_JPY", "2026-12-19T21:00:00Z", "2026-12-20T21:00:00Z"),
    );
    let calls = fake.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert!(
        calls[0]
            .starts_with("http://127.0.0.1:1/public/v1/klines?symbol=ETH_JPY&interval=1min&date=")
    );
}

#[test]
fn the_dataset_is_what_qrp_takes_as_crypto_trade_bars() {
    let s = spec();
    let d = &s["markets"]["CRYPTO"]["market.history"]["datasets"][0];
    assert_eq!(d["id"], DATASET);
    assert_eq!(d["shape"], "bar");
    assert_eq!(d["class"], "CRYPTO");
    assert_eq!(d["symbols"], json!(["BTC_JPY", "ETH_JPY", "XRP_JPY"]));
    assert_eq!(d["sides"], json!(["TRADE"]));
    assert_eq!(d["fields"], json!(["volume"]));
    assert_eq!(d["access"], "GRANTED");
    // GMO の 2021-04-15 は日本時間 6:00 から = UTC の前日 21:00。
    assert_eq!(d["granularity"]["MIN1"]["from"], "2021-04-14T21:00:00Z");
    assert_eq!(s["terms"]["storable"]["value"], "CONDITIONAL");
    assert_eq!(s["terms"]["redistribute"], "NO");
}

#[test]
fn one_gmo_day_is_asked_by_its_date_and_cut_at_six_in_the_morning_japan_time() {
    let fake = Arc::new(Fake::default());
    // GMO の 2026-12-08(火)= UTC 12-07 21:00 から 12-08 21:00。
    fake.on(
        "date=20261208",
        200,
        klines(&[
            "2026-12-07T21:00:00Z",
            "2026-12-07T21:01:00Z",
            "2026-12-08T20:59:00Z",
        ]),
    );
    let (p, sink) = provider(&fake, "2026-12-10T00:00:00Z");
    hello(&p, &sink, 1);
    let answer = call(
        &p,
        &sink,
        "market.history",
        history("BTC_JPY", "2026-12-07T21:00:00Z", "2026-12-09T00:00:00Z"),
    );
    let result = &answer["result"];
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["t"], "2026-12-07T21:00:00Z");
    assert_eq!(rows[0]["trade"], json!(["100", "101.5", "99.25", "100.5"]));
    assert_eq!(rows[0]["volume"], "0.0123");
    assert!(rows[0].get("bid").is_none() && rows[0].get("ask").is_none());
    assert_eq!(result["next_from"], "2026-12-08T21:00:00Z");
    assert_eq!(result["final_through"], "2026-12-09T23:55:00Z");
    let calls = fake.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].contains("/v1/klines?symbol=BTC_JPY&interval=1min&date=20261208"));
}

#[test]
fn the_saturday_maintenance_makes_no_rows() {
    let fake = Arc::new(Fake::default());
    // 2026-12-05 は土曜。日本時間 9:00〜11:00 = UTC 0:00〜2:00。
    fake.on(
        "date=20261205",
        200,
        klines(&[
            "2026-12-04T23:59:00Z",
            "2026-12-05T00:00:00Z",
            "2026-12-05T01:59:00Z",
            "2026-12-05T02:00:00Z",
        ]),
    );
    let (p, sink) = provider(&fake, "2026-12-10T00:00:00Z");
    hello(&p, &sink, 1);
    let answer = call(
        &p,
        &sink,
        "market.history",
        history("ETH_JPY", "2026-12-04T21:00:00Z", "2026-12-05T21:00:00Z"),
    );
    let times: Vec<&str> = answer["result"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["t"].as_str().unwrap())
        .collect();
    assert_eq!(times, ["2026-12-04T23:59:00Z", "2026-12-05T02:00:00Z"]);
    assert_eq!(answer["result"]["x-maintenance_dropped"], 2);
    assert!(answer["result"].get("next_from").is_none());
}

#[test]
fn the_same_hours_on_another_weekday_are_kept() {
    for (day, expected) in [
        ("2026-12-04T00:30:00Z", false), // 金曜
        ("2026-12-05T00:30:00Z", true),  // 土曜
        ("2026-12-05T02:00:00Z", false), // 土曜 11:00 日本時間
        ("2026-12-06T01:00:00Z", false), // 日曜
    ] {
        assert_eq!(in_maintenance(ms(day)), expected, "{day}");
    }
}

#[test]
fn rows_outside_the_asked_range_are_left_out() {
    let fake = Arc::new(Fake::default());
    fake.on(
        "date=20261208",
        200,
        klines(&[
            "2026-12-07T21:00:00Z",
            "2026-12-08T03:00:00Z",
            "2026-12-08T03:01:00Z",
        ]),
    );
    let (p, sink) = provider(&fake, "2026-12-10T00:00:00Z");
    hello(&p, &sink, 1);
    let answer = call(
        &p,
        &sink,
        "market.history",
        history("XRP_JPY", "2026-12-08T03:00:00Z", "2026-12-08T03:01:00Z"),
    );
    let rows = answer["result"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["t"], "2026-12-08T03:00:00Z");
}

#[test]
fn before_the_first_day_nothing_is_asked() {
    let fake = Arc::new(Fake::default());
    fake.on("date=20210415", 200, klines(&["2021-04-14T21:00:00Z"]));
    let (p, sink) = provider(&fake, "2026-12-10T00:00:00Z");
    hello(&p, &sink, 1);
    let answer = call(
        &p,
        &sink,
        "market.history",
        history("BTC_JPY", "2021-01-01T00:00:00Z", "2021-04-14T21:00:00Z"),
    );
    assert_eq!(answer["result"]["rows"], json!([]));
    assert!(fake.calls.lock().unwrap().is_empty());
    let answer = call(
        &p,
        &sink,
        "market.history",
        history("BTC_JPY", "2021-01-01T00:00:00Z", "2021-04-15T00:00:00Z"),
    );
    assert_eq!(answer["result"]["rows"].as_array().unwrap().len(), 1);
    assert!(fake.calls.lock().unwrap()[0].contains("date=20210415"));
}

#[test]
fn what_is_not_declared_is_refused_before_asking_gmo() {
    let fake = Arc::new(Fake::default());
    let (p, sink) = provider(&fake, "2026-12-10T00:00:00Z");
    let at_stage_0 = call(
        &p,
        &sink,
        "market.history",
        history("BTC_JPY", "2026-12-08T00:00:00Z", "2026-12-08T01:00:00Z"),
    );
    assert_eq!(at_stage_0["error"]["code"], "READ_ONLY_STAGE");
    hello(&p, &sink, 1);
    for (params, code) in [
        (
            history("BTC", "2026-12-08T00:00:00Z", "2026-12-08T01:00:00Z"),
            "INVALID_PARAMS",
        ),
        (
            history("BTC_JPY", "2026-12-08T00:00:30Z", "2026-12-08T01:00:00Z"),
            "INVALID_PARAMS",
        ),
        (
            history("BTC_JPY", "2026-12-08T01:00:00Z", "2026-12-08T01:00:00Z"),
            "INVALID_PARAMS",
        ),
        (
            json!({"dataset": "fx.m1", "symbol": "BTC_JPY", "granularity": "MIN1",
                   "from": "2026-12-08T00:00:00Z", "to": "2026-12-08T01:00:00Z"}),
            "NOT_SUPPORTED",
        ),
        (
            json!({"dataset": DATASET, "symbol": "BTC_JPY", "granularity": "DAY",
                   "from": "2026-12-08T00:00:00Z", "to": "2026-12-08T01:00:00Z"}),
            "NOT_SUPPORTED",
        ),
    ] {
        let answer = call(&p, &sink, "market.history", params);
        assert_eq!(answer["error"]["code"], code);
        assert_eq!(answer["error"]["retryable"], false);
        assert_eq!(answer["error"]["needs_human"], false);
    }
    assert_eq!(
        call(&p, &sink, "orders.place", json!({}))["error"]["code"],
        "METHOD_NOT_FOUND"
    );
    assert!(fake.calls.lock().unwrap().is_empty());
}

#[test]
fn a_bad_answer_and_an_unreachable_gmo_are_failures_not_rows() {
    let fake = Arc::new(Fake::default());
    fake.on(
        "date=20261208",
        200,
        json!({"status": 0, "data": [{"openTime": "1", "open": "1e3", "high": "1",
            "low": "1", "close": "1", "volume": "1"}]})
        .to_string(),
    );
    fake.on(
        "date=20261209",
        200,
        json!({"status": 0, "data": [{"openTime": "1", "open": "1", "high": "1",
            "low": "1", "close": "1"}]})
        .to_string(),
    );
    fake.on(
        "date=20261207",
        200,
        json!({"status": 5, "messages": [{"message_code": "ERR-5201", "message_string": "MAINTENANCE"}]})
            .to_string(),
    );
    let (p, sink) = provider(&fake, "2026-12-11T00:00:00Z");
    hello(&p, &sink, 1);
    let ask = |from: &str| {
        call(
            &p,
            &sink,
            "market.history",
            history("BTC_JPY", from, "2026-12-10T00:00:00Z"),
        )
    };
    assert_eq!(ask("2026-12-07T21:00:00Z")["error"]["code"], "INTERNAL");
    assert_eq!(ask("2026-12-08T21:00:00Z")["error"]["code"], "INTERNAL");
    let refused = ask("2026-12-06T21:00:00Z");
    // メンテナンス中(ERR-5201)は、0.3.x のキーの確かめと同じく、やり直せる CONNECT。
    assert_eq!(refused["error"]["code"], "CONNECT");
    assert_eq!(refused["error"]["retryable"], true);
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("ERR-5201")
    );
    let unreachable = ask("2026-12-09T21:00:00Z");
    assert_eq!(unreachable["error"]["code"], "CONNECT");
    assert_eq!(unreachable["error"]["retryable"], true);
}

/// やり直せるのは ERR-5201・5202・5003 だけ。ほかの断り(例: 銘柄の誤り)は UNKNOWN のまま。
#[test]
fn only_maintenance_and_congestion_are_retryable_refusals() {
    for (code, want, retry) in [
        ("ERR-5201", "CONNECT", true),
        ("ERR-5202", "CONNECT", true),
        ("ERR-5003", "CONNECT", true),
        ("ERR-5008", "UNKNOWN", false),
    ] {
        let fake = Arc::new(Fake::default());
        let (p, sink) = provider(&fake, "2026-12-19T00:00:00Z");
        hello(&p, &sink, 1);
        fake.on(
            "/v1/klines",
            200,
            json!({"status": 5, "messages": [{"message_code": code, "message_string": "x"}]})
                .to_string(),
        );
        let v = call(
            &p,
            &sink,
            "market.history",
            history("BTC_JPY", "2026-12-18T00:00:00Z", "2026-12-18T01:00:00Z"),
        );
        assert_eq!(v["error"]["code"], want, "{code}: {v}");
        assert_eq!(v["error"]["retryable"], retry, "{code}: {v}");
        assert!(
            v["error"]["message"].as_str().unwrap().contains(code),
            "{v}"
        );
    }
}

#[test]
fn the_gap_below_one_second_is_refused() {
    let args = |a: &[&str]| parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert!(args(&["--gap-ms", "999"]).is_err());
    assert!(args(&["--gap-ms", "1000"]).is_ok());
    assert!(args(&["--final-lag-s", "30"]).is_err());
    assert!(args(&["--base-url", "http://example.com"]).is_err());
    assert_eq!(args(&[]).unwrap().gap, Duration::from_millis(1000));
}

#[test]
fn the_pacer_spaces_the_requests() {
    let pacer = gmo::Pacer::new(Duration::from_millis(60));
    let started = std::time::Instant::now();
    for _ in 0..3 {
        pacer.wait();
    }
    assert!(started.elapsed() >= Duration::from_millis(120));
}

#[test]
fn shutdown_answers_and_stops() {
    let fake = Arc::new(Fake::default());
    let (p, sink) = provider(&fake, "2026-12-10T00:00:00Z");
    assert!(!p.handle(&json!({"id": 9, "method": "shutdown"}).to_string()));
    let text = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
    assert_eq!(serde_json::from_str::<Value>(text.trim()).unwrap()["id"], 9);
}

#[test]
fn a_trade_becomes_a_tick_a_ticker_a_quote_and_others_nothing() {
    let (channel, symbol, topic, t) = ws::message_of(
        r#"{"channel":"trades","price":"100.5","side":"BUY","size":"0.01","timestamp":"2026-12-15T10:00:01.123Z","symbol":"BTC_JPY"}"#,
    )
    .unwrap();
    assert_eq!(
        (channel, symbol.as_str(), topic),
        ("trades", "BTC_JPY", "market.ticks")
    );
    assert_eq!(
        t,
        json!({"symbol": "BTC_JPY", "price": "100.5", "side": "BUY", "size": "0.01",
            "t": "2026-12-15T10:00:01.123Z"})
    );
    let (_, _, topic, q) = ws::message_of(
        r#"{"channel":"ticker","ask":"101","bid":"100","high":"110","last":"100.5","low":"90","symbol":"ETH_JPY","timestamp":"2026-12-15T10:00:02.000Z","volume":"5"}"#,
    )
    .unwrap();
    assert_eq!(topic, "market.quote");
    assert_eq!(
        q,
        json!({"symbol": "ETH_JPY", "bid": "100", "ask": "101", "t": "2026-12-15T10:00:02.000Z",
            "x-last": "100.5", "x-t_is": "LAST_TRADE"})
    );
    for other in [
        r#"{"error":"ERR-5003 Request too many."}"#,
        r#"{"channel":"trades","price":"-1","side":"BUY","size":"1","timestamp":"x","symbol":"BTC_JPY"}"#,
        r#"{"channel":"trades","price":"1","side":"HOLD","size":"1","timestamp":"x","symbol":"BTC_JPY"}"#,
        r#"{"channel":"orderbooks","symbol":"BTC_JPY","timestamp":"x"}"#,
        "not json",
    ] {
        assert!(ws::message_of(other).is_none(), "{other}");
    }
}

#[test]
fn subscribe_grants_ticks_and_quotes_of_declared_symbols_only_from_stage_1() {
    let fake = Arc::new(Fake::default());
    let (p, sink) = provider(&fake, "2026-12-15T00:00:00Z");
    let ask = json!({"topics": [{"topic": "market.ticks", "keys": ["BTC_JPY"]}]});
    let before = call(&p, &sink, "subscribe", ask);
    assert_eq!(before["result"]["denied"][0]["reason"], "READ_ONLY_STAGE");
    hello(&p, &sink, 1);
    // 偽の WebSocket の口(ws://127.0.0.1:9)にはつながらないが、答えは購読を受けたと返す。
    let s = call(
        &p,
        &sink,
        "subscribe",
        json!({"topics": [{"topic": "market.ticks", "keys": ["BTC_JPY", "DOGE_JPY"]},
            {"topic": "market.quote"}, {"topic": "orders"}]}),
    );
    assert_eq!(
        s["result"]["granted"][0],
        json!({"topic": "market.ticks", "keys": ["BTC_JPY"]})
    );
    assert_eq!(s["result"]["granted"][1]["keys"], json!(SYMBOLS));
    assert_eq!(s["result"]["denied"][0]["topic"], "orders");
    assert_eq!(s["result"]["denied"][0]["reason"], "NOT_SUPPORTED");
    let none = call(
        &p,
        &sink,
        "subscribe",
        json!({"topics": [{"topic": "market.ticks", "keys": ["DOGE_JPY"]}]}),
    );
    assert_eq!(none["result"]["denied"][0]["reason"], "INVALID_PARAMS");
    let kinds = &spec()["markets"]["CRYPTO"]["market.subscribe"]["kinds"];
    assert_eq!(kinds["ticks"]["access"], "GRANTED");
    assert_eq!(kinds["quote"]["access"], "GRANTED");
}

fn lines_of(sink: &Sink) -> Vec<Value> {
    let text = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
    // 書きかけの最後の行(別のスレッドが書いている途中)は、次の回に読む。
    text.lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn wait_for(sink: &Sink, done: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        let lines = lines_of(sink);
        if done(&lines) || std::time::Instant::now() > deadline {
            return lines;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn emitter_into(sink: &Sink, epoch: u64) -> Arc<ws::Emitter> {
    Arc::new(ws::Emitter::new(
        Box::new(sink.clone()),
        epoch,
        Box::new(|| "2026-12-15T10:00:00.000Z".to_string()),
    ))
}

/// 手元の偽の WebSocket(GMO の形)へつなぎ、約定とレートを1つずつ購読し、届いたものを
/// 通知にし、切れたら epoch を進める。
#[test]
fn the_streamer_subscribes_each_channel_and_turns_messages_into_events() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(stream).unwrap();
        let mut asked = Vec::new();
        for _ in 0..2 {
            asked.push(socket.read().unwrap().into_text().unwrap().to_string());
        }
        for m in [
            json!({"channel": "trades", "price": "100", "side": "SELL", "size": "0.1",
                "timestamp": "2026-12-15T10:00:01.000Z", "symbol": "BTC_JPY"}),
            json!({"channel": "ticker", "ask": "101", "bid": "99", "last": "100", "high": "1",
                "low": "1", "volume": "1", "timestamp": "2026-12-15T10:00:01.000Z",
                "symbol": "BTC_JPY"}),
        ] {
            socket
                .send(tungstenite::Message::text(m.to_string()))
                .unwrap();
        }
        socket.close(None).unwrap();
        let _ = socket.flush();
        asked
    });
    let sink = Sink::default();
    let emitter = emitter_into(&sink, 7);
    let streamer = Arc::new(ws::Streamer::new(&format!("ws://127.0.0.1:{port}")));
    streamer.want(ws::TRADES, &["BTC_JPY"], &emitter);
    streamer.want(ws::TICKER, &["BTC_JPY"], &emitter);
    let asked: Vec<Value> = server
        .join()
        .unwrap()
        .iter()
        .map(|a| serde_json::from_str(a).unwrap())
        .collect();
    assert_eq!(
        asked,
        [
            json!({"command": "subscribe", "channel": "ticker", "symbol": "BTC_JPY"}),
            json!({"command": "subscribe", "channel": "trades", "symbol": "BTC_JPY"}),
        ]
    );
    let lines = wait_for(&sink, |l| l.iter().any(|l| l["data"]["state"] == "DOWN"));
    let topics: Vec<&str> = lines.iter().map(|l| l["event"].as_str().unwrap()).collect();
    assert_eq!(
        topics,
        ["session", "market.ticks", "market.quote", "session"]
    );
    assert_eq!(lines[1]["data"]["side"], "SELL");
    assert_eq!(lines[2]["data"]["bid"], "99");
    assert_eq!(
        (lines[1]["epoch"].as_str(), lines[1]["seq"].as_u64()),
        (Some("e7"), Some(2))
    );
    assert_eq!(
        (lines[3]["epoch"].as_str(), lines[3]["seq"].as_u64()),
        (Some("e8"), Some(1))
    );
}

/// 購読が断られたら(GMO の ERR-5003 など)、同じ購読を間をあけて頼み直す。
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
        let trade = json!({"channel": "trades", "price": "100", "side": "BUY", "size": "1",
            "timestamp": "2026-12-15T10:00:01.000Z", "symbol": "XRP_JPY"});
        socket
            .send(tungstenite::Message::text(trade.to_string()))
            .unwrap();
        socket.close(None).unwrap();
        let _ = socket.flush();
        (first, second, waited)
    });
    let sink = Sink::default();
    let emitter = emitter_into(&sink, 1);
    let streamer = Arc::new(ws::Streamer::new(&format!("ws://127.0.0.1:{port}")));
    streamer.want(ws::TRADES, &["XRP_JPY"], &emitter);
    let (first, second, waited) = server.join().unwrap();
    let ask = json!({"command": "subscribe", "channel": "trades", "symbol": "XRP_JPY"});
    assert_eq!(serde_json::from_str::<Value>(&first).unwrap(), ask);
    assert_eq!(serde_json::from_str::<Value>(&second).unwrap(), ask);
    // 断られたあとは、ふだんの間隔(1.1秒)の倍を空ける。
    assert!(waited >= Duration::from_millis(2_000), "{waited:?}");
    let lines = wait_for(&sink, |l| l.iter().any(|l| l["event"] == "market.ticks"));
    assert!(lines.iter().any(|l| l["event"] == "market.ticks"));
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
    let sink = Sink::default();
    let emitter = emitter_into(&sink, 1);
    let streamer = Arc::new(
        ws::Streamer::new(&format!("ws://127.0.0.1:{port}"))
            .with_silence_max(Duration::from_millis(1_200)),
    );
    streamer.want(ws::TRADES, &["BTC_JPY"], &emitter);
    let lines = wait_for(&sink, |l| l.iter().any(|l| l["data"]["state"] == "DOWN"));
    let _ = hold.send(());
    server.join().unwrap();
    let down = lines
        .iter()
        .find(|l| l["data"]["state"] == "DOWN")
        .expect("a silent socket is given up");
    assert_eq!(down["epoch"], "e2");
    assert_eq!(down["data"]["reason"], "SOURCE_DISCONNECTED");
}
