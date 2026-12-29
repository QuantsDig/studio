//! 値が時刻だけの関数であること、足と流れる値がつながること、宣言と断り方を確かめる。

use super::*;

const SHAPE: Shape = Shape {
    seed: 1,
    speed: 1_000,
    swing: 1_000,
    fine: false,
};
/// 2026-11-23T00:00:00Z。
const T0: i64 = 1_795_392_000_000;

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Sink {
    fn lines(&self) -> Vec<Value> {
        let text = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

fn provider(now: i64) -> (Provider, Sink) {
    let sink = Sink::default();
    let provider = Provider {
        shape: SHAPE,
        tick_ms: 500,
        venue: None,
        fill_ms: 0,
        perf: false,
        pairs: (0..DEFAULT_PAIRS).collect(),
        first_ms: FIRST_MS,
        stage: AtomicU8::new(0),
        emitter: Arc::new(Emitter {
            out: Mutex::new((Box::new(sink.clone()), 0)),
            clock: Box::new(move || now),
        }),
        wanted: Arc::new(Mutex::new(Vec::new())),
        running: Arc::new(AtomicBool::new(false)),
    };
    (provider, sink)
}

fn hello(p: &Provider, stage: u8) {
    assert!(p.handle(&json!({"id": 1, "method": "hello", "params": {"protocol": {"min": "0.1", "max": "0.2"}, "stage": stage}}).to_string()));
}

fn history(p: &Provider, symbol: &str, from: i64, to: i64) {
    p.handle(
        &json!({"id": 2, "method": "market.history", "params": {"dataset": "fx.m1",
            "symbol": symbol, "granularity": "MIN1", "from": rfc3339_ms(from), "to": rfc3339_ms(to)}})
        .to_string(),
    );
}

#[test]
fn a_value_depends_on_the_time_and_the_settings_alone() {
    // 初めの15本(実在の名前の14本と DIG/JPY)。架空のペアは長い波を持つので別の試験で見る。
    for (pair, &(_, level, spread)) in PAIRS.iter().enumerate().take(universe::FIRST) {
        let a = rate(&SHAPE, pair, T0 + 12_250);
        assert_eq!(a, rate(&SHAPE, pair, T0 + 12_250));
        assert_eq!(a.1 - a.0, spread);
        // Within a few percent of the invented level, whenever.
        for day in [0, 37, 211, 1_000] {
            let m = mid(&SHAPE, pair, T0 + day * DAY_MS);
            let off = (m - level * MID_UNIT).abs() as f64 / (level * MID_UNIT) as f64;
            assert!(off < 0.08, "{pair} {day} {m}");
        }
    }
    let other = Shape { seed: 2, ..SHAPE };
    assert_ne!(rate(&SHAPE, 0, T0), rate(&other, 0, T0));
    // A larger swing moves further from the level; a faster clock is the same path sooner.
    let wide = Shape {
        swing: 4_000,
        ..SHAPE
    };
    let level = PAIRS[0].1 * MID_UNIT;
    let (near, far) = (mid(&SHAPE, 0, T0) - level, mid(&wide, 0, T0) - level);
    assert!((far - 4 * near).abs() <= 4, "{near} {far}");
    let fast = Shape {
        speed: 2_000,
        ..SHAPE
    };
    assert_eq!(mid(&fast, 0, T0 / 2), mid(&SHAPE, 0, T0));
}

/// The values are integer arithmetic alone, so every machine gives these exact numbers. A change
/// here changes every synthetic rate and bar (and what was stored from them before).
#[test]
fn the_values_are_fixed_numbers() {
    let got: Vec<i64> = [0, 7, 13]
        .iter()
        .flat_map(|&pair| [0, 12_250, 37 * DAY_MS].map(|d| mid(&SHAPE, pair, T0 + d)))
        .collect();
    assert_eq!(got, FIXED_MIDS);
    // Between grid points the value moves in a straight line, and each wave's lattice is
    // continuous across its own boundary.
    let (a, b, c) = (
        mid(&SHAPE, 0, T0),
        mid(&SHAPE, 0, T0 + 125),
        mid(&SHAPE, 0, T0 + 250),
    );
    assert!((2 * b - a - c).abs() <= 2, "{a} {b} {c}");
    assert_eq!(
        rate(&SHAPE, 0, T0).0,
        (2 * a - 2 * MID_UNIT + MID_UNIT).div_euclid(2 * MID_UNIT)
    );
}

const FIXED_MIDS: [i64; 9] = [
    152_549_940,
    152_553_072,
    151_980_276,
    112_304_666,
    112_302_697,
    110_329_482,
    87_154_506,
    87_153_129,
    88_028_083,
];

#[test]
fn text_is_a_decimal_of_the_pairs_digits() {
    assert_eq!(text(0, 148_203), "148.203");
    assert_eq!(text(0, 148_003), "148.003");
    assert_eq!(text(7, 108_201), "1.08201");
    assert_eq!(text(13, 85_300), "0.85300");
}

#[test]
fn a_bar_is_the_four_prices_of_the_rates_of_its_minute() {
    let minute = T0 + 17 * MINUTE_MS;
    let (bid, ask) = bar(&SHAPE, 0, minute);
    let rates: Vec<i64> = (0..240)
        .map(|k| rate(&SHAPE, 0, minute + k * GRID_MS).0)
        .collect();
    assert_eq!(bid[0], text(0, rates[0]));
    assert_eq!(bid[1], text(0, *rates.iter().max().unwrap()));
    assert_eq!(bid[2], text(0, *rates.iter().min().unwrap()));
    assert_eq!(bid[3], text(0, rates[239]));
    assert_eq!(ask[0], text(0, rates[0] + 2));
    // The minute moves: not one flat price.
    assert_ne!(bid[1], bid[2]);
}

#[test]
fn history_gives_the_finished_minutes_a_day_at_a_time() {
    let now = T0 + 3 * DAY_MS + 90_500;
    let (p, sink) = provider(now);
    history(&p, "USD_JPY", T0, T0 + DAY_MS);
    assert_eq!(sink.lines()[0]["error"]["code"], "READ_ONLY_STAGE");
    hello(&p, 1);
    history(&p, "USD_JPY", T0, T0 + 2 * DAY_MS);
    history(&p, "USD_JPY", T0 + 3 * DAY_MS, T0 + 4 * DAY_MS);
    history(&p, "XAU_USD", T0, T0 + DAY_MS);
    history(&p, "USD_JPY", T0 + DAY_MS, T0);
    let lines = sink.lines();
    let day = &lines[2]["result"];
    let rows = day["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1440);
    assert_eq!(rows[0]["t"], rfc3339_ms(T0));
    assert_eq!(rows[1439]["t"], rfc3339_ms(T0 + DAY_MS - MINUTE_MS));
    assert_eq!(day["next_from"], rfc3339_ms(T0 + DAY_MS));
    let (bid, ask) = bar(&SHAPE, 0, T0);
    assert_eq!(rows[0]["bid"], json!(bid));
    assert_eq!(rows[0]["ask"], json!(ask));
    // The minute being made is not final: one finished minute of the last day, no more to ask.
    let last = &lines[3]["result"];
    assert_eq!(last["rows"].as_array().unwrap().len(), 1);
    assert_eq!(
        last["final_through"],
        rfc3339_ms(T0 + 3 * DAY_MS + MINUTE_MS)
    );
    assert!(last.get("next_from").is_none());
    assert_eq!(lines[4]["error"]["code"], "INVALID_PARAMS");
    assert_eq!(lines[5]["error"]["code"], "INVALID_PARAMS");
}

#[test]
fn quotes_are_the_rates_of_the_grid_and_only_the_changed_ones() {
    let mut sent = [None; PAIRS.len()];
    let first = quotes(&SHAPE, &[0, 7], T0 + 500, &mut sent);
    assert_eq!(first.len(), 2);
    let (bid, ask) = rate(&SHAPE, 0, T0 + 500);
    assert_eq!(
        first[0],
        json!({"symbol": "USD_JPY", "bid": text(0, bid), "ask": text(0, ask),
            "t": "2026-11-23T00:00:00.5Z"})
    );
    // The same instant again: nothing changed, nothing is told.
    assert!(quotes(&SHAPE, &[0, 7], T0 + 500, &mut sent).is_empty());
}

#[test]
fn only_quotes_are_subscribed_and_the_declaration_says_the_values_are_invented() {
    let (p, sink) = provider(T0);
    hello(&p, 1);
    // Marked as running, so that the test starts no thread.
    p.running.store(true, Ordering::Relaxed);
    p.handle(
        &json!({"id": 3, "method": "subscribe", "params": {"topics": [
        {"topic": "market.quote", "keys": ["EUR_USD", "XAU_USD"]}, {"topic": "orders"}]}})
        .to_string(),
    );
    p.handle(&json!({"id": 4, "method": "spec"}).to_string());
    p.handle(&json!({"id": 5, "method": "orders.place", "params": {}}).to_string());
    let lines = sink.lines();
    assert_eq!(lines[0]["result"]["epoch"], "e1");
    assert_eq!(
        lines[1]["result"]["granted"],
        json!([{"topic": "market.quote", "keys": ["EUR_USD"]}])
    );
    assert_eq!(lines[1]["result"]["denied"][0]["reason"], "NOT_SUPPORTED");
    assert_eq!(*p.wanted.lock().unwrap(), vec![7]);
    let spec = &lines[2]["result"];
    assert_eq!(spec["x-synthetic"], true);
    let dataset = &spec["markets"]["FX"]["market.history"]["datasets"][0];
    assert_eq!(dataset["sides"], json!(["BID", "ASK"]));
    assert_eq!(dataset["symbols"].as_array().unwrap().len(), 14);
    assert_eq!(spec["terms"]["storable"]["value"], "CONDITIONAL");
    assert_eq!(lines[3]["error"]["code"], "METHOD_NOT_FOUND");
}

#[test]
fn settings_are_checked() {
    let args = |list: &[&str]| parse_args(&list.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    let cfg = args(&[
        "--speed",
        "4",
        "--swing",
        "2.5",
        "--tick-ms",
        "250",
        "--seed",
        "9",
    ])
    .unwrap();
    assert_eq!(
        cfg.shape,
        Shape {
            seed: 9,
            speed: 4_000,
            swing: 2_500,
            fine: false
        }
    );
    assert_eq!(cfg.tick_ms, 250);
    assert!(args(&["--tick-ms", "300"]).is_err());
    assert!(args(&["--tick-ms", "330"]).is_err());
    for ok in ["50", "100", "150", "200", "250", "500", "5000"] {
        assert_eq!(args(&["--tick-ms", ok]).unwrap().tick_ms.to_string(), ok);
    }
    assert!(args(&["--speed", "0"]).is_err());
    assert!(args(&["--swing", "50"]).is_err());
    assert!(args(&["--base-url", "x"]).is_err());
}

fn perf_provider(now: i64) -> (Provider, Sink) {
    let (mut provider, sink) = provider(now);
    provider.venue = Some(Arc::new(venue::Venue::new(SHAPE)));
    provider.perf = true;
    (provider, sink)
}

fn answer(p: &Provider, sink: &Sink, method: &str, params: Value) -> Value {
    p.handle(&json!({"id": 9, "method": method, "params": params}).to_string());
    sink.lines().last().unwrap().clone()
}

#[test]
fn the_perf_venue_is_declared_only_with_perf_and_orders_need_stage_2() {
    let (plain, sink) = provider(T0);
    hello(&plain, 2);
    assert_eq!(
        answer(&plain, &sink, "orders.list", json!({}))["error"]["code"],
        "METHOD_NOT_FOUND"
    );
    let (perf, sink) = perf_provider(T0);
    hello(&perf, 1);
    assert_eq!(sink.lines()[0]["result"]["provider"]["name"], "synth-perf");
    let spec = answer(&perf, &sink, "spec", json!({}))["result"].clone();
    assert_eq!(spec["provider"]["name"], "synth-perf");
    assert!(spec["features"]["orders.place"]["order_types"].is_array());
    let accounts = answer(&perf, &sink, "accounts.list", json!({}))["result"].clone();
    assert_eq!(accounts["accounts"][0]["env"], "PAPER");
    let refused = answer(&perf, &sink, "orders.place", json!({"client_id": "a1"}));
    assert_eq!(refused["error"]["code"], "READ_ONLY_STAGE");
}

#[test]
fn a_market_order_fills_at_the_synthetic_rate_and_opens_a_position() {
    let (perf, sink) = perf_provider(T0);
    hello(&perf, 2);
    let (_, ask) = rate(&SHAPE, 0, T0);
    let placed = answer(
        &perf,
        &sink,
        "orders.place",
        json!({"client_id": "m1",
        "instrument": {"market": "FX", "symbol": "USD_JPY"}, "side": "BUY", "quantity": "1000",
        "order_type": {"kind": "MARKET"}, "position_effect": "OPEN"}),
    )["result"]
        .clone();
    assert_eq!(placed["state"], "FILLED", "{placed}");
    assert_eq!(placed["avg_price"], text(0, ask));
    assert_eq!(placed["x-fills"][0]["position_effect"], "OPEN");
    // The same client_id again is the same order, not a second one.
    let again = answer(
        &perf,
        &sink,
        "orders.place",
        json!({"client_id": "m1",
        "instrument": {"market": "FX", "symbol": "USD_JPY"}, "side": "BUY", "quantity": "1000",
        "order_type": {"kind": "MARKET"}, "position_effect": "OPEN"}),
    )["result"]
        .clone();
    assert_eq!(again["x-fills"], placed["x-fills"]);
    let positions = answer(&perf, &sink, "account.positions", json!({}))["result"].clone();
    assert_eq!(positions["positions"].as_array().unwrap().len(), 1);
    let id = positions["positions"][0]["position_id"].clone();
    // Closing it by its id at the market leaves no position and a realized profit or loss.
    let closed = answer(
        &perf,
        &sink,
        "orders.place",
        json!({"client_id": "c1",
        "instrument": {"market": "FX", "symbol": "USD_JPY"}, "side": "SELL", "quantity": "1000",
        "order_type": {"kind": "MARKET"}, "position_effect": "CLOSE",
        "close": {"positions": [{"id": id, "quantity": "1000"}]}}),
    )["result"]
        .clone();
    assert_eq!(closed["state"], "FILLED");
    assert!(closed["x-fills"][0]["realized_pnl"].is_string());
    let positions = answer(&perf, &sink, "account.positions", json!({}))["result"].clone();
    assert!(positions["positions"].as_array().unwrap().is_empty());
    let fills = answer(&perf, &sink, "fills.list", json!({}))["result"].clone();
    assert_eq!(fills["fills"].as_array().unwrap().len(), 2);
    // A market order outside its bound expires.
    let bound = text(0, ask - 100);
    let expired = answer(
        &perf,
        &sink,
        "orders.place",
        json!({"client_id": "m2",
        "instrument": {"market": "FX", "symbol": "USD_JPY"}, "side": "BUY", "quantity": "1000",
        "order_type": {"kind": "MARKET", "bound": bound}, "position_effect": "OPEN"}),
    )["result"]
        .clone();
    assert_eq!(
        (expired["state"].as_str(), expired["reason"].as_str()),
        (Some("EXPIRED"), Some("PRICE_BOUND"))
    );
}

#[test]
fn an_entry_with_its_stop_and_take_waits_fills_and_its_stop_closes_it() {
    let venue = venue::Venue::new(SHAPE);
    let (bid, ask) = rate(&SHAPE, 0, T0);
    // A buy limit far below the rate rests; its stop and take wait for the entry.
    let order = |id: &str, price: i64| {
        json!({"client_id": id, "instrument": {"market": "FX", "symbol": "USD_JPY"}, "side": "BUY",
            "quantity": "1000", "position_effect": "OPEN",
            "order_type": {"kind": "LIMIT", "price": text(0, price)},
            "protect": {"kind": "OCO", "stop_price": text(0, bid + 5_000), "limit_price": text(0, ask + 50_000)}})
    };
    let resting = venue.place(&order("e1", ask - 50_000), T0, T0).unwrap();
    assert_eq!(resting["state"], "PENDING");
    let legs = resting["x-legs"].as_array().unwrap();
    assert_eq!(
        legs.iter()
            .map(|l| l["status"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["ORDERED", "WAITING", "WAITING"]
    );
    assert_eq!(venue.tick(T0 + 10), 0);
    let cancelled = venue.cancel(&json!({"client_id": "e1"}), T0 + 20).unwrap();
    assert_eq!(cancelled["state"], "CANCELLED");
    assert!(venue.cancel(&json!({"client_id": "e1"}), T0 + 30).is_err());
    // A buy limit above the ask fills at once; its stop (above the bid) is reached in the same
    // look, which closes the position and takes the take-profit away.
    let filled = venue.place(&order("e2", ask + 100), T0, T0).unwrap();
    let statuses = |record: &Value| -> Vec<String> {
        record["x-legs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["status"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        statuses(&filled),
        ["EXECUTED", "CANCELED", "EXECUTED"],
        "{filled}"
    );
    assert_eq!(filled["state"], "FILLED");
    // A resting limit just under the ask fills on the first later look whose ask reaches it.
    let price = ask - 1;
    let reached = (1..60_000)
        .map(|k| T0 + k * 10)
        .find(|t| rate(&SHAPE, 0, *t).1 <= price)
        .expect("the rate moves a step within ten minutes");
    let wait = json!({"client_id": "e3", "instrument": {"market": "FX", "symbol": "USD_JPY"},
        "side": "BUY", "quantity": "1000", "position_effect": "OPEN",
        "order_type": {"kind": "LIMIT", "price": text(0, price)}});
    assert_eq!(venue.place(&wait, T0, T0).unwrap()["state"], "PENDING");
    assert_eq!(venue.tick(reached - 10), 0);
    assert_eq!(venue.tick(reached), 1);
    let done = venue.list(&json!({"client_id": "e3"}), reached)["orders"][0].clone();
    assert_eq!(
        (done["state"].as_str(), done["avg_price"].as_str()),
        (
            Some("FILLED"),
            Some(text(0, rate(&SHAPE, 0, reached).1).as_str())
        )
    );
    assert_eq!(
        venue.positions(T0)["positions"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn the_perf_settings_are_checked() {
    let args = |a: &[&str]| parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert!(args(&["--tick-ms", "10"]).is_err());
    assert!(args(&["--fill-ms", "5"]).is_err());
    let perf = args(&["--perf", "--tick-ms", "10", "--fill-ms", "5"]).unwrap();
    assert_eq!((perf.perf, perf.tick_ms, perf.fill_ms), (true, 10, 5));
    assert!(args(&["--perf", "--tick-ms", "15"]).is_err());
}

#[test]
fn the_bundled_declaration_is_a_synthetic_provider_run_by_the_hidden_command() {
    let loaded =
        qrp_provider::manifest::Manifest::parse(DECLARATION.as_bytes(), std::path::Path::new("."))
            .unwrap();
    let m = loaded.manifest;
    assert_eq!(m.name, NAME);
    assert_eq!(m.version, VERSION);
    assert!(m.synthetic);
    assert_eq!(m.hosts.as_deref(), Some(&[][..]));
    let argv = m.command(&Default::default()).unwrap().unwrap();
    let exe = if cfg!(windows) {
        "quantsdig.exe"
    } else {
        "quantsdig"
    };
    assert_eq!(argv, [exe, PROVIDER_ARG, COMMAND_NAME]);
}

#[test]
fn times_are_utc_text_with_the_milliseconds_the_old_way() {
    assert_eq!(rfc3339_millis(T0), "2026-11-23T00:00:00Z");
    assert_eq!(rfc3339_millis(T0 + 250), "2026-11-23T00:00:00.25Z");
    assert_eq!(rfc3339_millis(T0 + 1_007), "2026-11-23T00:00:01.007Z");
    assert_eq!(rfc3339_ms(T0 + 999), "2026-11-23T00:00:00Z");
    assert_eq!(ms_of("2026-11-23T00:00:00Z"), Some(T0));
    assert_eq!(ms_of("2026-11-23T00:00:00.25Z"), Some(T0 + 250));
    assert_eq!(ms_of("2026-11-23T00:00:00.123456Z"), Some(T0 + 123));
    // Only UTC with Z (QuantsDig sends that); an offset is refused rather than misread.
    assert_eq!(ms_of("2026-11-23T09:00:00+09:00"), None);
    assert_eq!(
        rfc3339_millis(ms_of("2026-11-23T00:00:00.5Z").unwrap()),
        "2026-11-23T00:00:00.5Z"
    );
}

/// 架空のペア XTS_JPY(画面の表示 DIG/JPY)は `--pairs` で名指した時だけ扱う。引数なしは今までの14ペア。
#[test]
fn the_made_up_pair_is_streamed_only_when_named() {
    let args = |a: &[&str]| parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(args(&[]).unwrap().pairs, (0..14).collect::<Vec<_>>());
    assert_eq!(args(&["--pairs", "XTS_JPY"]).unwrap().pairs, [14]);
    assert_eq!(
        args(&["--pairs", "XTS_JPY,USD_JPY,XTS_JPY"]).unwrap().pairs,
        [0, 14]
    );
    assert!(args(&["--pairs", "ZAR_JPY"]).is_err());
    assert!(args(&["--pairs", ""]).is_err());
    assert!(args(&["--perf", "--pairs", "XTS_JPY"]).is_ok());

    // 引数なし: XTS_JPY は宣言にも履歴にも無い。
    let (plain, sink) = provider(T0);
    hello(&plain, 1);
    history(&plain, "XTS_JPY", T0 - 120_000, T0);
    assert_eq!(
        sink.lines().last().unwrap()["error"]["code"],
        "INVALID_PARAMS"
    );

    // --pairs XTS_JPY: 宣言・履歴・購読・その時のレートはそのペアだけ。
    let (mut only, sink) = perf_provider(T0);
    only.pairs = vec![14];
    hello(&only, 2);
    let spec = answer(&only, &sink, "spec", json!({}))["result"].clone();
    assert_eq!(
        spec["markets"]["FX"]["market.history"]["datasets"][0]["symbols"],
        json!(["XTS_JPY"])
    );
    assert_eq!(spec["markets"]["FX"]["market.snapshot"]["max_keys"], 1);
    history(&only, "USD_JPY", T0 - 120_000, T0);
    assert_eq!(
        sink.lines().last().unwrap()["error"]["code"],
        "INVALID_PARAMS"
    );
    history(&only, "XTS_JPY", T0 - 120_000, T0);
    let rows = sink.lines().last().unwrap()["result"]["rows"].clone();
    assert_eq!(rows.as_array().unwrap().len(), 2, "{rows}");
    let (bid, ask) = bar(&SHAPE, 14, T0 - 120_000);
    assert_eq!(
        (rows[0]["bid"].clone(), rows[0]["ask"].clone()),
        (json!(bid), json!(ask))
    );
    let quote = answer(&only, &sink, "market.snapshot", json!({}))["result"].clone();
    let symbols: Vec<&str> = quote["quotes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["symbol"].as_str().unwrap())
        .collect();
    assert_eq!(symbols, ["XTS_JPY"]);
    let denied = answer(
        &only,
        &sink,
        "subscribe",
        json!({"topics": [{"topic": "market.quote", "keys": ["USD_JPY"]}]}),
    )["result"]
        .clone();
    assert_eq!(denied["denied"][0]["reason"], "INVALID_PARAMS", "{denied}");
    // にせの取引先も、そのペアの注文だけ受ける。
    let order = |pair: &str, id: &str| {
        json!({"client_id": id,
        "instrument": {"market": "FX", "symbol": pair}, "side": "BUY", "quantity": "1000",
        "order_type": {"kind": "MARKET"}, "position_effect": "OPEN"})
    };
    let refused = answer(&only, &sink, "orders.place", order("USD_JPY", "u1"));
    assert_eq!(refused["error"]["code"], "ORDER_NOT_ALLOWED", "{refused}");
    let placed = answer(&only, &sink, "orders.place", order("XTS_JPY", "x1"))["result"].clone();
    assert_eq!(placed["state"], "FILLED", "{placed}");
    assert_eq!(placed["avg_price"], text(14, rate(&SHAPE, 14, T0).1));
}

/// 架空のペアを足しても、今までの14ペアの値は変わらない(値はペアの位置と時刻だけで決まる。
/// 下の数は足す前の版で計算したもの)。
#[test]
fn the_fourteen_pairs_keep_their_values() {
    let mut h: u64 = 0;
    for pair in 0..14 {
        for k in 0..50 {
            let (bid, ask) = rate(&SHAPE, pair, T0 + k * 37_250);
            h = mix(h ^ bid as u64 ^ ((ask as u64) << 32));
        }
    }
    assert_eq!(h, PINNED_FOURTEEN);
}
const PINNED_FOURTEEN: u64 = 15_334_128_455_116_291_449;

/// `--venue`: にせの取引先だけを付ける。名前は synth-fx のまま、流し方もふつう(刻みは 250 ms から)。
#[test]
fn the_venue_alone_keeps_the_name_and_the_plain_stream() {
    let args = |a: &[&str]| parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    let cfg = args(&["--venue", "--pairs", "XTS_JPY", "--fill-ms", "5"]).unwrap();
    assert!(cfg.venue && !cfg.perf);
    assert_eq!(cfg.fill_ms, 5);
    assert!(args(&["--venue", "--tick-ms", "10"]).is_err());
    assert!(args(&["--fill-ms", "5"]).is_err());
    assert!(args(&["--perf"]).unwrap().venue);

    let (mut p, sink) = provider(T0);
    p.venue = Some(Arc::new(venue::Venue::new(SHAPE)));
    p.pairs = vec![14];
    hello(&p, 2);
    assert_eq!(sink.lines()[0]["result"]["provider"]["name"], "synth-fx");
    let spec = answer(&p, &sink, "spec", json!({}))["result"].clone();
    assert_eq!(spec["provider"]["name"], "synth-fx");
    assert!(spec["features"]["orders.place"]["order_types"].is_array());
    assert_ne!(
        spec["markets"]["FX"]["market.subscribe"]["x-note"],
        json!("刻みごとに、値が同じでも全ペアを通知 market.quote {symbol, bid, ask, t} にする")
    );
    let placed = answer(
        &p,
        &sink,
        "orders.place",
        json!({"client_id": "v1",
        "instrument": {"market": "FX", "symbol": "XTS_JPY"}, "side": "SELL", "quantity": "1000",
        "order_type": {"kind": "MARKET"}, "position_effect": "OPEN"}),
    )["result"]
        .clone();
    assert_eq!(placed["state"], "FILLED", "{placed}");
    assert_eq!(placed["avg_price"], text(14, rate(&SHAPE, 14, T0).0));
}

// ---- 複数ペアの構成(universe.rs) ----

/// 架空のペアの名前の並び(`--pairs set13` の順)。
const SET13: [&str; 13] = [
    "XTS_JPY", "LUM_JPY", "VRX_JPY", "ZNR_JPY", "KOV_JPY", "NVA_JPY", "ORX_JPY", "PYX_JPY",
    "VRX_LUM", "KOV_ORX", "TLR_JPY", "WEV_JPY", "QIN_JPY",
];

fn pair_of_name(name: &str) -> usize {
    PAIRS.iter().position(|p| p.0 == name).unwrap()
}

fn args(list: &[&str]) -> Result<Config, String> {
    parse_args(&list.iter().map(|s| s.to_string()).collect::<Vec<_>>())
}

/// 単独の DIG/JPY の値は、複数ペアの構成を足す前と1分足まで同じ(main で取った値)。
#[test]
fn the_single_pair_values_are_what_they_were() {
    let dig = pair_of_name("XTS_JPY");
    assert_eq!(dig, universe::DIG);
    let (bid, ask) = bar(&SHAPE, dig, T0);
    assert_eq!(
        bid,
        ["99.468", "99.473", "99.467", "99.470"].map(String::from)
    );
    assert_eq!(
        ask,
        ["99.471", "99.476", "99.470", "99.473"].map(String::from)
    );
    let (bid, ask) = bar(&SHAPE, dig, T0 + 1_000 * MINUTE_MS);
    assert_eq!(
        bid,
        ["99.383", "99.389", "99.377", "99.378"].map(String::from)
    );
    assert_eq!(
        ask,
        ["99.386", "99.392", "99.380", "99.381"].map(String::from)
    );
    // 既定の14本と DIG/JPY 単独では、細かい揺れは付かない。
    for pairs in ["XTS_JPY", "USD_JPY,EUR_USD"] {
        let cfg = args(&["--pairs", pairs]).unwrap();
        assert!(!cfg.shape.fine, "{pairs}");
        assert_eq!(cfg.tick_ms, 500);
    }
    assert!(!args(&[]).unwrap().shape.fine);
}

#[test]
fn the_sets_name_the_pairs_and_a_universe_streams_every_tenth_of_a_second() {
    let set = |name: &str| args(&["--pairs", name]).unwrap();
    assert_eq!(set("set3").pairs, vec![15, 16, 17]);
    let names = |cfg: &Config| -> Vec<&str> { cfg.pairs.iter().map(|&p| PAIRS[p].0).collect() };
    assert_eq!(names(&set("set13")), SET13);
    assert_eq!(set("set9").pairs.len(), 9);
    assert_eq!(set("set9").pairs[0], universe::DIG);
    // 架空のペアが入る時だけ、細かい揺れと100ミリ秒の既定。名指しがあればそれに従う。
    assert!(set("set3").shape.fine);
    assert_eq!(set("set3").tick_ms, 100);
    assert_eq!(
        args(&["--pairs", "set3", "--tick-ms", "250"])
            .unwrap()
            .tick_ms,
        250
    );
    assert!(args(&["--pairs", "set99"]).is_err());
}

#[test]
fn the_universe_depends_on_the_time_and_the_seed_alone() {
    let shape = Shape {
        fine: true,
        ..SHAPE
    };
    for name in SET13 {
        let pair = pair_of_name(name);
        let (_, level, spread) = PAIRS[pair];
        let a = rate(&shape, pair, T0 + 12_250);
        assert_eq!(a, rate(&shape, pair, T0 + 12_250), "{name}");
        assert_eq!(a.1 - a.0, spread, "{name}");
        // 水準の近く(型によって幅は違う)にいて、負にも0にもならない。
        for day in [0, 9, 37, 211, 1_000] {
            let m = mid(&shape, pair, T0 + day * DAY_MS);
            let off = (m - level * MID_UNIT).abs() as f64 / (level * MID_UNIT) as f64;
            assert!(off < 0.3, "{name} day {day}: {off}");
        }
        let other = Shape { seed: 2, ..shape };
        assert_ne!(
            mid(&shape, pair, T0 + 5 * DAY_MS),
            mid(&other, pair, T0 + 5 * DAY_MS),
            "{name}"
        );
    }
    // 速さと揺れも、前の通貨ペアと同じに効く。
    let fast = Shape {
        speed: 2_000,
        ..shape
    };
    let lum = pair_of_name("LUM_JPY");
    let (a, b) = (
        mid(&fast, lum, T0 / 2 + 100_000),
        mid(&shape, lum, T0 + 200_000),
    );
    // 細かい揺れは時刻のままなので、波の部分(水準からの離れ)だけを比べる。
    let level = PAIRS[lum].1 * MID_UNIT;
    assert!(((a - level) - (b - level)).abs() < 8 * MID_UNIT, "{a} {b}");
}

/// 通貨ペアの分足の終値を、`days` 日、1分おきに(値そのものから)取る。
fn closes(shape: &Shape, name: &str, days: i64) -> Vec<f64> {
    let pair = pair_of_name(name);
    (0..days * 1_440)
        .map(|k| mid(shape, pair, T0 + k * MINUTE_MS) as f64 / MID_UNIT as f64)
        .collect()
}

/// `step` 分ごとの対数の変化。
fn changes(values: &[f64], step: usize) -> Vec<f64> {
    (0..values.len() - step)
        .step_by(step)
        .map(|i| (values[i + step] / values[i]).ln())
        .collect()
}

fn correlation(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len() as f64;
    let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
    let cov: f64 = a.iter().zip(b).map(|(x, y)| (x - ma) * (y - mb)).sum();
    let (va, vb): (f64, f64) = (
        a.iter().map(|x| (x - ma).powi(2)).sum(),
        b.iter().map(|y| (y - mb).powi(2)).sum(),
    );
    cov / (va * vb).sqrt()
}

#[test]
fn the_universe_moves_together_against_and_alone() {
    let shape = Shape {
        fine: true,
        ..SHAPE
    };
    let dig = changes(&closes(&shape, "XTS_JPY", 8), 60);
    let corr = |name: &str| correlation(&changes(&closes(&shape, name, 8), 60), &dig);
    // 連動(正)・逆行(負)・連動の小さめ・円の要因と共通の要因を足した連動。
    assert!(corr("LUM_JPY") > 0.7, "{}", corr("LUM_JPY"));
    assert!(corr("VRX_JPY") < -0.7, "{}", corr("VRX_JPY"));
    assert!(corr("ORX_JPY") > 0.4 && corr("ORX_JPY") < corr("LUM_JPY"));
    assert!(corr("TLR_JPY") > 0.4, "{}", corr("TLR_JPY"));
    // 逆行の通貨を連動の通貨で割った組は、強い逆行。
    assert!(corr("VRX_LUM") < -0.7, "{}", corr("VRX_LUM"));
    // DIG と関わりを持たせない組は、ほぼ無関係。
    for name in ["ZNR_JPY", "KOV_JPY", "PYX_JPY", "WEV_JPY", "QIN_JPY"] {
        assert!(corr(name).abs() < 0.3, "{name} {}", corr(name));
    }
    // 同じ波形の写しではない: 連動の組どうしでも、1分の変化は一致しない。
    let lum = changes(&closes(&shape, "LUM_JPY", 8), 1);
    let tlr = changes(&closes(&shape, "TLR_JPY", 8), 1);
    assert!(correlation(&lum, &tlr) < 0.95);
}

#[test]
fn the_styles_differ_in_how_far_they_keep_going() {
    let shape = Shape {
        fine: true,
        ..SHAPE
    };
    // 4時間のあいだの正味の動き ÷ 1時間ごとの動きの絶対値の合計(1 に近いほど一方向に進む。帯の中を行き来すれば小さい)。
    let keeping = |name: &str| {
        let v = closes(&shape, name, 30);
        let (mut net, mut path) = (0.0, 0.0);
        for start in (0..v.len() - 240).step_by(240) {
            net += (v[start + 240] - v[start]).abs();
            path += (0..4)
                .map(|h| (v[start + 60 * (h + 1)] - v[start + 60 * h]).abs())
                .sum::<f64>();
        }
        net / path
    };
    let (trend, range, plain) = (keeping("ZNR_JPY"), keeping("KOV_JPY"), keeping("QIN_JPY"));
    let (trend2, range2) = (keeping("PYX_JPY"), keeping("KOV_ORX"));
    assert!(
        trend > range && trend2 > range2,
        "{trend} {range} {trend2} {range2}"
    );
    assert!(trend > plain || trend2 > plain, "{trend} {trend2} {plain}");
    // 帯のペアは、同じ長さの間の動き(水準に対する割合の幅)が小さい。
    let spread = |name: &str| {
        let v = closes(&shape, name, 30);
        let mean = v.iter().sum::<f64>() / v.len() as f64;
        (v.iter().cloned().fold(f64::MIN, f64::max) - v.iter().cloned().fold(f64::MAX, f64::min))
            / mean
    };
    assert!(
        spread("KOV_JPY") < spread("QIN_JPY"),
        "{} {}",
        spread("KOV_JPY"),
        spread("QIN_JPY")
    );
}

#[test]
fn shocks_come_from_the_time_and_the_seed_and_only_in_the_styles_that_have_them() {
    let shape = Shape {
        fine: true,
        ..SHAPE
    };
    let cell = universe::CELL_MS;
    let steps = |c: usize, style: universe::Style, seed: u64| {
        let shape = Shape { seed, ..shape };
        // 20秒おき、20日ぶんで、段差が立ち上がる20秒の間の変化を見る。
        (0..20 * 24 * 180)
            .map(|k| T0 + k * 20_000)
            .filter(|&t| universe::shock_sum(&shape, c, style, t + 20_000) != 0)
            .count()
    };
    let nva = universe::CURRENCIES
        .iter()
        .position(|c| c.style == universe::Style::Shock)
        .unwrap();
    let wev = universe::CURRENCIES
        .iter()
        .position(|c| c.style == universe::Style::Rebound)
        .unwrap();
    assert!(steps(nva, universe::Style::Shock, 1) > 0);
    assert!(steps(wev, universe::Style::Rebound, 1) > 0);
    assert_eq!(steps(0, universe::Style::Plain, 1), 0);
    assert_eq!(steps(0, universe::Style::Trend, 1), 0);
    // 種が替われば、起きる時刻も替わる。同じ種なら同じ。
    let at = |seed| {
        (0..200)
            .map(|k| {
                universe::shock_sum(
                    &Shape { seed, ..shape },
                    nva,
                    universe::Style::Shock,
                    T0 + k * cell / 20,
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(at(1), at(1));
    assert_ne!(at(1), at(2));
}

/// 1分足は、流れるレートと同じ関数の値から作る。未来の値は混ざらない(足の分の中だけ)。
#[test]
fn a_universe_bar_is_made_from_the_rates_inside_its_minute() {
    let shape = Shape {
        fine: true,
        ..SHAPE
    };
    for name in SET13 {
        let pair = pair_of_name(name);
        let minute = T0 + 17 * MINUTE_MS;
        let (bid, _) = bar(&shape, pair, minute);
        let rates: Vec<i64> = (0..240)
            .map(|k| rate(&shape, pair, minute + k * GRID_MS).0)
            .collect();
        assert_eq!(bid[0], text(pair, rates[0]), "{name}");
        assert_eq!(bid[1], text(pair, *rates.iter().max().unwrap()), "{name}");
        assert_eq!(bid[2], text(pair, *rates.iter().min().unwrap()), "{name}");
        assert_eq!(bid[3], text(pair, rates[239]), "{name}");
        // 同じ分の足は、あとから(次の分以降の値を出してから)頼んでも変わらない。
        let _later = rate(&shape, pair, minute + 5 * MINUTE_MS);
        assert_eq!(bar(&shape, pair, minute).0, bid, "{name}");
    }
}

#[test]
fn history_of_a_universe_pair_stops_at_the_finished_minute() {
    let now = T0 + 3 * DAY_MS + 90_500;
    let sink = Sink::default();
    let mut cfg = args(&["--pairs", "set13"]).unwrap();
    cfg.shape.speed = SHAPE.speed;
    let p = Provider {
        shape: cfg.shape,
        tick_ms: cfg.tick_ms,
        venue: None,
        fill_ms: 0,
        perf: false,
        pairs: cfg.pairs.clone(),
        first_ms: cfg.first_ms,
        stage: AtomicU8::new(0),
        emitter: Arc::new(Emitter {
            out: Mutex::new((Box::new(sink.clone()), 0)),
            clock: Box::new(move || now),
        }),
        wanted: Arc::new(Mutex::new(Vec::new())),
        running: Arc::new(AtomicBool::new(false)),
    };
    hello(&p, 1);
    history(&p, "VRX_LUM", T0 + 3 * DAY_MS, T0 + 4 * DAY_MS);
    history(&p, "USD_JPY", T0, T0 + DAY_MS);
    p.handle(&json!({"id": 4, "method": "spec"}).to_string());
    let lines = sink.lines();
    let last = &lines[1]["result"];
    assert_eq!(last["rows"].as_array().unwrap().len(), 1);
    assert_eq!(
        last["final_through"],
        rfc3339_ms(T0 + 3 * DAY_MS + MINUTE_MS)
    );
    // 扱っていない通貨ペアは断る(14本は、この構成では出さない)。
    assert_eq!(lines[2]["error"]["code"], "INVALID_PARAMS");
    let symbols = lines[3]["result"]["markets"]["FX"]["market.history"]["datasets"][0]["symbols"]
        .as_array()
        .unwrap();
    assert_eq!(symbols.len(), 13);
}

/// 三角の関係: クロスは円建ての2つの値の割り算で作る。細かい揺れ(刻みの数個)を除いて合う。
#[test]
fn the_crosses_are_the_quotients_of_the_yen_pairs() {
    let shape = Shape {
        fine: true,
        ..SHAPE
    };
    for (cross, num, den) in [
        ("VRX_LUM", "VRX_JPY", "LUM_JPY"),
        ("KOV_ORX", "KOV_JPY", "ORX_JPY"),
    ] {
        for k in 0..2_000 {
            let t = T0 + k * 37 * MINUTE_MS + 913;
            let x = mid(&shape, pair_of_name(cross), t) as f64 / MID_UNIT as f64 / 1e5;
            let (a, b) = (
                mid(&shape, pair_of_name(num), t) as f64 / MID_UNIT as f64 / 1e3,
                mid(&shape, pair_of_name(den), t) as f64 / MID_UNIT as f64 / 1e3,
            );
            // 3つの細かい揺れ(それぞれ最大6刻み)ぶんの余裕。
            assert!(((x - a / b) / x).abs() < 3e-4, "{cross} {t}: {x} {}", a / b);
        }
    }
}

/// 全ペアが毎秒3回以上変わり、同じ瞬間には揃わない。時刻をずらしても同じ種なら同じ値。
#[test]
fn every_pair_changes_at_least_three_times_a_second_and_not_together() {
    let cfg = args(&["--pairs", "set13"]).unwrap();
    assert_eq!(cfg.tick_ms, 100);
    let pairs = cfg.pairs.clone();
    let mut sent = [None; PAIRS.len()];
    let mut counts = vec![0usize; pairs.len()];
    let mut together = 0;
    let seconds = 60;
    for k in 0..seconds * 10 {
        let at = T0 + 7 * DAY_MS + k * 100;
        let changed: Vec<usize> = quotes(&cfg.shape, &pairs, at, &mut sent)
            .iter()
            .map(|q| {
                pairs
                    .iter()
                    .position(|&p| PAIRS[p].0 == q["symbol"])
                    .unwrap()
            })
            .collect();
        if k > 0 {
            for &i in &changed {
                counts[i] += 1;
            }
            together += (changed.len() == pairs.len()) as usize;
        }
    }
    for (i, &n) in counts.iter().enumerate() {
        assert!(
            n >= 3 * seconds as usize,
            "{}: {n} 回/{seconds} 秒",
            PAIRS[pairs[i]].0
        );
    }
    assert!(together <= 2, "{together}");
    // 同じ種なら、別の時刻から数え直しても同じレートが出る。
    let again = quotes(
        &cfg.shape,
        &pairs,
        T0 + 7 * DAY_MS + 5_000,
        &mut [None; PAIRS.len()],
    );
    assert_eq!(
        again,
        quotes(
            &cfg.shape,
            &pairs,
            T0 + 7 * DAY_MS + 5_000,
            &mut [None; PAIRS.len()]
        )
    );
}

/// 長い波: 架空のペアは数か月〜数年の上げ下げを持ち(型で幅が違う)、DIG/JPY は変わらず小さい。
#[test]
fn the_universe_has_months_and_years_long_swings_and_dig_does_not() {
    let shape = Shape {
        fine: true,
        ..SHAPE
    };
    // 約4年を10日おきに。
    let span = |name: &str| {
        let pair = pair_of_name(name);
        let v: Vec<f64> = (0..150)
            .map(|k| mid(&shape, pair, T0 + k * 10 * DAY_MS) as f64)
            .collect();
        let mean = v.iter().sum::<f64>() / v.len() as f64;
        (v.iter().cloned().fold(f64::MIN, f64::max) - v.iter().cloned().fold(f64::MAX, f64::min))
            / mean
    };
    assert!(span("XTS_JPY") < 0.05, "{}", span("XTS_JPY"));
    // 型で幅が違う: 帯の中のペアは狭く、トレンドと固有の動きは広い。
    assert!(span("KOV_JPY") < 0.08, "{}", span("KOV_JPY"));
    assert!(span("PYX_JPY") > 0.10, "{}", span("PYX_JPY"));
    assert!(span("QIN_JPY") > 0.10, "{}", span("QIN_JPY"));
    // 数か月の波が効いている: 90日の動きの大きさが、DIG/JPY の数倍ある組がある。
    let ninety = |name: &str| {
        let pair = pair_of_name(name);
        let v: Vec<f64> = (0..16)
            .map(|k| mid(&shape, pair, T0 + k * 90 * DAY_MS) as f64)
            .collect();
        v.windows(2)
            .map(|w| ((w[1] / w[0]).ln()).abs())
            .sum::<f64>()
            / 15.0
    };
    assert!(ninety("QIN_JPY") > 2.0 * ninety("XTS_JPY"));
}

#[test]
fn the_start_of_the_history_is_a_setting() {
    let cfg = args(&["--history-from", "2021-01-01"]).unwrap();
    assert_eq!(cfg.first_ms, 1_609_459_200_000);
    assert_eq!(args(&[]).unwrap().first_ms, FIRST_MS);
    assert!(args(&["--history-from", "1999-12-31"]).is_err());
    assert!(args(&["--history-from", "2999-01-01"]).is_err());
    assert!(args(&["--history-from", "2021-01-01T00:00:00Z"]).is_err());
    assert!(args(&["--history-from", "yesterday"]).is_err());
    // 始まりより前の分は返さず、declaration の from も同じ。
    let (p, sink) = provider(T0 + 3 * DAY_MS);
    let p = Provider {
        first_ms: cfg.first_ms,
        ..p
    };
    hello(&p, 1);
    history(&p, "USD_JPY", cfg.first_ms - DAY_MS, cfg.first_ms);
    p.handle(&json!({"id": 4, "method": "spec"}).to_string());
    let lines = sink.lines();
    assert_eq!(lines[1]["result"]["rows"].as_array().unwrap().len(), 0);
    assert_eq!(
        lines[2]["result"]["markets"]["FX"]["market.history"]["datasets"][0]["granularity"]["MIN1"]
            ["from"],
        "2021-01-01T00:00:00Z"
    );
}

/// 流したレートで作った足(値の変わった時の通知だけから、前の値を持ち越して作る)と、履歴の足が、
/// 間隔が250ミリ秒以下ならすべての通貨ペアで必ず一致する。起動し直した(別の `Provider`)後も同じ。
#[test]
fn the_bars_made_of_the_streamed_rates_are_the_history_bars() {
    for tick in ["250", "200", "150", "100", "50"] {
        let cfg = args(&["--pairs", "set13", "--tick-ms", tick]).unwrap();
        let tick_ms: i64 = tick.parse().unwrap();
        let now = T0 + 5 * DAY_MS;
        let build = |now: i64| {
            let sink = Sink::default();
            let p = Provider {
                shape: cfg.shape,
                tick_ms: cfg.tick_ms,
                venue: None,
                fill_ms: 0,
                perf: false,
                pairs: cfg.pairs.clone(),
                first_ms: cfg.first_ms,
                stage: AtomicU8::new(0),
                emitter: Arc::new(Emitter {
                    out: Mutex::new((Box::new(sink.clone()), 0)),
                    clock: Box::new(move || now),
                }),
                wanted: Arc::new(Mutex::new(Vec::new())),
                running: Arc::new(AtomicBool::new(false)),
            };
            hello(&p, 1);
            (p, sink)
        };
        let (first, sink_a) = build(now);
        let (second, sink_b) = build(now + 3 * DAY_MS); // 別の時刻に起動し直した
        let start = T0 + 2 * DAY_MS + 7 * 3_600_000;
        let minutes = 12;
        for name in SET13 {
            history(&first, name, start, start + minutes * MINUTE_MS);
            history(&second, name, start, start + minutes * MINUTE_MS);
        }
        let (lines_a, lines_b) = (sink_a.lines(), sink_b.lines());
        for (n, name) in SET13.iter().enumerate() {
            let pair = pair_of_name(name);
            let rows = lines_a[n + 1]["result"]["rows"].as_array().unwrap();
            assert_eq!(rows.len(), minutes as usize, "{name} tick {tick}");
            assert_eq!(
                lines_b[n + 1]["result"]["rows"],
                lines_a[n + 1]["result"]["rows"],
                "{name} tick {tick}: 起動し直した後"
            );
            // 通知から作る: 通知の無い刻みは、前の値のまま。
            let mut sent = [None; PAIRS.len()];
            let mut held = None;
            for (m, row) in rows.iter().enumerate() {
                let minute = start + m as i64 * MINUTE_MS;
                let mut bids = Vec::new();
                for k in 0..MINUTE_MS / tick_ms {
                    let at = minute + k * tick_ms;
                    for q in quotes(&cfg.shape, &[pair], at, &mut sent) {
                        held = Some((
                            q["bid"].as_str().unwrap().to_string(),
                            q["ask"].as_str().unwrap().to_string(),
                        ));
                    }
                    bids.push(held.clone().unwrap());
                }
                let value = |s: &str| s.parse::<f64>().unwrap();
                let pick = |side: usize, f: fn(f64, f64) -> f64, init: f64| {
                    bids.iter()
                        .map(|b| value(if side == 0 { &b.0 } else { &b.1 }))
                        .fold(init, f)
                };
                for (side, key) in [(0, "bid"), (1, "ask")] {
                    let made = [
                        value(if side == 0 { &bids[0].0 } else { &bids[0].1 }),
                        pick(side, f64::max, f64::MIN),
                        pick(side, f64::min, f64::MAX),
                        value(if side == 0 {
                            &bids.last().unwrap().0
                        } else {
                            &bids.last().unwrap().1
                        }),
                    ];
                    let held_bar: Vec<f64> = row[key]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|v| value(v.as_str().unwrap()))
                        .collect();
                    assert_eq!(
                        made.to_vec(),
                        held_bar,
                        "{name} tick {tick} minute {m} {key}"
                    );
                }
            }
        }
    }
}

/// 架空のペアを流す構成の宣言には、銘柄ごとの `instruments` が付く。既定の14本と DIG/JPY 単独には付かない
/// (宣言のない提供元と同じに読まれる)。
#[test]
fn the_universe_declares_its_instruments_and_the_plain_declarations_do_not() {
    let spec_of = |pairs: &str| {
        let cfg = args(&["--pairs", pairs]).unwrap();
        spec(cfg.tick_ms, &cfg.pairs, cfg.first_ms)
    };
    let dataset = |s: &Value| s["markets"]["FX"]["market.history"]["datasets"][0].clone();
    assert!(dataset(&spec_of("XTS_JPY")).get("instruments").is_none());
    assert!(
        dataset(&spec_of("USD_JPY,EUR_USD"))
            .get("instruments")
            .is_none()
    );
    let d = dataset(&spec_of("set13"));
    let instruments = d["instruments"].as_array().unwrap();
    let keys: Vec<&str> = instruments
        .iter()
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    // `symbols` と同じキーの集合(同じ並び)。
    assert_eq!(json!(keys), d["symbols"]);
    let by = |key: &str| {
        instruments
            .iter()
            .find(|i| i["key"] == key)
            .unwrap()
            .clone()
    };
    assert_eq!(by("XTS_JPY")["display"], "DIG/JPY");
    assert_eq!(by("XTS_JPY")["base"], "DIG");
    assert_eq!(
        by("LUM_JPY"),
        json!({"key": "LUM_JPY", "display": "LUM/JPY", "base": "LUM", "quote": "JPY",
            "price_digits": 3, "tick": "0.001", "pip": "0.01", "synthetic": true})
    );
    assert_eq!(
        by("VRX_LUM"),
        json!({"key": "VRX_LUM", "display": "VRX/LUM", "base": "VRX", "quote": "LUM",
            "price_digits": 5, "tick": "0.00001", "pip": "0.0001", "synthetic": true})
    );
    // 宣言の桁と刻み: 流れる値の小数の桁が、宣言した桁と同じ。
    for pair in cfg_pairs("set13") {
        let (bid, ask) = rate(
            &Shape {
                fine: true,
                ..SHAPE
            },
            pair,
            T0 + 777,
        );
        let digits = by(PAIRS[pair].0)["price_digits"].as_u64().unwrap() as usize;
        for v in [bid, ask] {
            let t = text(pair, v);
            assert_eq!(t.split_once('.').unwrap().1.len(), digits, "{t}");
        }
    }
}

fn cfg_pairs(set: &str) -> Vec<usize> {
    args(&["--pairs", set]).unwrap().pairs
}
