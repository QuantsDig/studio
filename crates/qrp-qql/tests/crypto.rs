//! The kinds that read a pair's bars, over the 1-minute bars of a crypto asset
//! (`crypto_bar_m1`): the prices of the trades, the BID and the ASK set `spread_bps` of the
//! price apart around them. Every value here is synthetic.

use qrp_data::{CryptoBar, DataPlane, View};
use serde_json::{Value, json};
use tempfile::TempDir;

const MINUTE: i64 = 60_000_000;
/// 2026-11-23 00:00 UTC, 09:00 in Japan.
const START: i64 = 1_795_392_000_000_000;

/// Six minutes of BTC/JPY whose four prices are one value each: 100,000, 101,000, 103,000,
/// 102,000, 99,000 and 104,000 yen. The minute after the third has no trade, so no bar.
fn world() -> (TempDir, View) {
    world_of(&[
        (0, 100_000.0),
        (1, 101_000.0),
        (2, 103_000.0),
        (4, 102_000.0),
        (5, 99_000.0),
        (6, 104_000.0),
    ])
}

/// BTC/JPY with a bar of one value at each of the minutes given (counted from 09:00).
fn world_of(minutes: &[(i64, f64)]) -> (TempDir, View) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let bars: Vec<CryptoBar> = minutes
        .iter()
        .map(|&(minute, price)| CryptoBar {
            open_time: START + minute * MINUTE,
            prices: [price; 4],
            volume: 1.0,
        })
        .collect();
    ingest.add_crypto_bars("BTC_JPY", &bars).unwrap();
    ingest.publish().unwrap();
    (root, plane.open_view().unwrap())
}

fn trial(change: &dyn Fn(&mut Value)) -> Value {
    let mut query = json!({
        "kind": "fx_trial", "asset": "gmo.crypto.btcjpy.m1", "frame": "m1", "spread_bps": 20,
        "from": "2026-11-23", "to": "2026-11-24",
        "long": {"entry": "m.close > 100500 & m.close < 101500", "max_bars": 2},
        "slippage_bps": 0, "carry_bps_per_day": 4,
    });
    change(&mut query);
    query
}

fn run_trial(view: &View, query: &Value) -> Value {
    qrp_qql::fx_trial::run(view, &qrp_qql::fx_trial::compile(query).unwrap()).unwrap()
}

fn near(value: &Value, expected: f64) -> bool {
    value.as_f64().is_some_and(|v| (v - expected).abs() < 1e-6)
}

/// `fx_bars` of a crypto asset: a bar a minute with a trade, the BID and the ASK
/// `spread_bps` of the price apart around the trade prices; the minute without a trade has
/// no bar, a width of 1 is a yen, and the answer says the quotes are assumed.
#[test]
fn the_bars_of_a_crypto_asset_are_its_trade_prices_with_the_spread_given() {
    let (_root, view) = world();
    let query = json!({
        "kind": "fx_bars", "asset": "gmo.crypto.btcjpy.m1", "frame": "m1", "spread_bps": 20,
        "from": "2026-11-23", "to": "2026-11-24",
    });
    let compiled = qrp_qql::fx::compile(&query).unwrap();
    assert_eq!(compiled.canonical["asset"], "gmo.crypto.btcjpy.m1");
    assert_eq!(compiled.canonical["spread_bps"], json!(20.0));
    let result = qrp_qql::fx::run(&view, &compiled).unwrap();
    assert_eq!(result["asset"], "gmo.crypto.btcjpy.m1");
    assert_eq!(result["pair"], "BTC_JPY");
    assert_eq!(result["pip_size"], json!(1.0));
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[0][0], "2026-11-23T09:00+09:00");
    // 20 bps of 100,000 yen is 200 yen: 100 below and 100 above.
    assert!(near(&rows[0][4], 99_900.0) && near(&rows[0][8], 100_100.0));
    assert!(near(&rows[0][9], 100_000.0) && near(&rows[0][10], 200.0));
    // The minute at 09:03 had no trade.
    assert_eq!(rows[2][0], "2026-11-23T09:02+09:00");
    assert_eq!(rows[3][0], "2026-11-23T09:04+09:00");
    assert_eq!(result["held"]["minutes"], 6);
    let notes = result["notes"].to_string();
    assert!(
        notes.contains("spread_bps（20") && notes.contains("known-limits K34"),
        "{notes}"
    );
    // A longer frame is made of the same minutes.
    let mut longer = query.clone();
    longer["frame"] = json!("m5");
    let longer = qrp_qql::fx::run(&view, &qrp_qql::fx::compile(&longer).unwrap()).unwrap();
    let rows = longer["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!((&rows[0][11], &rows[1][11]), (&json!(4), &json!(2)));
    assert!(near(&rows[0][2], 103_000.0 * 0.999));
}

/// A trial over a crypto asset: decided at a minute's close, bought at the next bar's open
/// at the ASK of the spread given, sold at the BID; the pips are yen.
#[test]
fn a_trial_buys_at_the_ask_and_sells_at_the_bid_of_the_spread_given() {
    let (_root, view) = world();
    let result = run_trial(&view, &trial(&|_| {}));
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    // Decided at 09:01 (101,000), bought at 09:02's open and sold two bars later at 09:05's
    // (the minute at 09:03 has no bar).
    assert_eq!(rows[0][0], "2026-11-23T09:02+09:00");
    assert!(near(&rows[0][2], 103_000.0 * 1.001), "{}", rows[0][2]);
    assert_eq!(rows[0][3], "2026-11-23T09:05+09:00");
    assert!(near(&rows[0][4], 99_000.0 * 0.999), "{}", rows[0][4]);
    assert!(near(&rows[0][8], 99_000.0 * 0.999 - 103_000.0 * 1.001));
    assert!(near(&rows[0][13], 206.0));
    assert_eq!(result["asset"], "gmo.crypto.btcjpy.m1");
    assert_eq!(result["pip_size"], json!(1.0));
    assert!(result["notes"].to_string().contains("known-limits K34"));
    // The spread is the query's own: another one is another query, with other fills.
    let exact = trial(&|q| q["spread_bps"] = json!(0));
    assert_ne!(
        qrp_qql::fx_trial::compile(&trial(&|_| {})).unwrap().id,
        qrp_qql::fx_trial::compile(&exact).unwrap().id
    );
    let exact = run_trial(&view, &exact);
    assert!(near(&exact["rows"][0][2], 103_000.0));
    assert!(near(&exact["rows"][0][8], -4_000.0));
}

/// A position held over 6:00 of Japan pays the day's carry on its entry price; one entered
/// at the bar that begins at 6:00 does not pay that 6:00.
#[test]
fn a_position_held_over_six_pays_the_carry_of_a_day() {
    // 05:58 to 06:02 of the next day in Japan (09:00 and 21 hours less two minutes).
    let before_six = 21 * 60 - 2;
    let (_root, view) = world_of(&[
        (before_six, 200_000.0),
        (before_six + 1, 201_000.0),
        (before_six + 2, 201_000.0),
        (before_six + 3, 201_000.0),
        (before_six + 4, 201_000.0),
    ]);
    let query = |entry: &str, carry: f64| {
        trial(&|q| {
            q["spread_bps"] = json!(0);
            q["carry_bps_per_day"] = json!(carry);
            q["to"] = json!("2026-11-25");
            q["long"] = json!({"entry": entry, "max_bars": 2});
        })
    };
    // Decided at 05:58, bought at 05:59 and sold at 06:01: over 6:00 once.
    let over = run_trial(&view, &query("m.close < 200500", 4.0));
    let row = &over["rows"][0];
    assert_eq!(row[0], "2026-11-24T05:59+09:00");
    assert_eq!(row[3], "2026-11-24T06:01+09:00");
    assert!(near(&row[7], -0.0004), "{}", row[7]);
    assert!(near(&row[8], -0.0004 * 201_000.0), "{}", row[8]);
    assert!(
        over["notes"].to_string().contains("carry_bps_per_day（4"),
        "{}",
        over["notes"]
    );
    // The same trade without the rate moved nothing: another query.
    let free = run_trial(&view, &query("m.close < 200500", 0.0));
    assert!(near(&free["rows"][0][7], 0.0));
    assert_ne!(
        qrp_qql::fx_trial::compile(&query("m.close < 200500", 4.0))
            .unwrap()
            .id,
        qrp_qql::fx_trial::compile(&query("m.close < 200500", 0.0))
            .unwrap()
            .id
    );
    // Decided at 05:59, bought at 06:00 and sold at 06:02: that 6:00 is not paid.
    let after = run_trial(&view, &query("m.close > 200500", 4.0));
    assert_eq!(after["rows"][0][0], "2026-11-24T06:00+09:00");
    assert!(near(&after["rows"][0][7], 0.0), "{}", after["rows"][0][7]);

    let refused = |change: &dyn Fn(&mut Value), part: &str| {
        let error = qrp_qql::fx_trial::compile(&trial(change))
            .err()
            .expect("refused");
        assert!(error.message.contains(part), "{}", error.message);
    };
    refused(
        &|q| {
            q.as_object_mut().unwrap().remove("carry_bps_per_day");
        },
        "carry_bps_per_day が要ります",
    );
    refused(
        &|q| q["carry_bps_per_day"] = json!(101),
        "carry_bps_per_day が要ります",
    );
    let fx = json!({
        "kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
        "from": "2026-11-23", "to": "2026-11-24", "slippage_bps": 0,
        "long": {"entry": "m.close > 1", "max_bars": 1}, "carry_bps_per_day": 4,
    });
    let error = qrp_qql::fx_trial::compile(&fx).err().expect("refused");
    assert!(
        error.message.contains("暗号資産の asset"),
        "{}",
        error.message
    );
}

/// `fx_search` reads the same bars; what a crypto asset cannot give is refused with the
/// reason.
#[test]
fn a_search_reads_the_same_bars_and_what_cannot_be_read_is_refused() {
    let (_root, view) = world();
    let search = json!({
        "kind": "fx_search", "asset": "gmo.crypto.btcjpy.m1", "frame": "m1", "spread_bps": 20,
        "from": "2026-11-23", "to": "2026-11-24", "where": "m.close > 101500",
    });
    let compiled = qrp_qql::fx_search::compile(&search).unwrap();
    assert_eq!(compiled.canonical["spread_bps"], json!(20.0));
    let found = qrp_qql::fx_search::run(&view, &compiled).unwrap();
    assert_eq!(found["rows"].as_array().unwrap().len(), 3);

    let refused = |query: Value, part: &str| {
        let error = match query["kind"].as_str() {
            Some("fx_shapes") => qrp_qql::fx_shapes::compile(&query).err(),
            Some("fx_bars") => qrp_qql::fx::compile(&query).err(),
            _ => qrp_qql::fx_trial::compile(&query).err(),
        }
        .expect("refused");
        assert_eq!(error.code, "QQL_INVALID_QUERY");
        assert!(error.message.contains(part), "{}", error.message);
    };
    refused(
        trial(&|q| {
            q.as_object_mut().unwrap().remove("spread_bps");
        }),
        "spread_bps（0以上 10000 未満の数",
    );
    refused(trial(&|q| q["spread_bps"] = json!(-1)), "spread_bps（0以上");
    refused(
        trial(&|q| q["spread_bps"] = json!(10_000)),
        "spread_bps（0以上",
    );
    refused(
        trial(&|q| q["asset"] = json!("gmo.crypto.dogejpy.m1")),
        "はありません",
    );
    refused(
        trial(&|q| {
            q["asset"] = json!("gmo.fx.usdjpy.m1");
        }),
        "暗号資産の asset（gmo.crypto.<銘柄>.m1）のときだけ",
    );
    refused(
        json!({"kind": "fx_shapes", "asset": "gmo.crypto.btcjpy.m1", "frame": "m1",
            "from": "2026-11-23", "to": "2026-11-24", "k": 1}),
        "spread_bps（0以上 10000 未満の数",
    );
    // The series of the currency market, and the bars of a pair, are not read.
    for (entry, part) in [
        ("m.base_rate > 0", "政策金利"),
        ("eurusd.close > 1", "ほかの通貨ペアの足"),
    ] {
        let query = trial(&|q| q["long"] = json!({"entry": entry, "max_bars": 1}));
        let error = match qrp_qql::fx_trial::compile(&query) {
            Ok(compiled) => qrp_qql::fx_trial::run(&view, &compiled).err(),
            Err(error) => Some(error),
        }
        .expect("refused");
        assert!(error.message.contains(part), "{}", error.message);
    }
}

/// `fx_shapes` of a crypto asset: the peaks and the valleys of the trade prices (the
/// middle of the BID and the ASK assumed around them), whatever spread is written.
#[test]
fn the_shapes_of_a_crypto_asset_are_of_its_trade_prices() {
    let (_root, view) = world();
    let shapes = |spread_bps: f64| {
        let query = json!({
            "kind": "fx_shapes", "asset": "gmo.crypto.btcjpy.m1", "frame": "m1",
            "spread_bps": spread_bps, "from": "2026-11-23", "to": "2026-11-24", "k": 1,
        });
        let compiled = qrp_qql::fx_shapes::compile(&query).unwrap();
        assert_eq!(compiled.canonical["spread_bps"], json!(spread_bps));
        qrp_qql::fx_shapes::run(&view, &compiled).unwrap()
    };
    let result = shapes(20.0);
    assert_eq!(result["asset"], "gmo.crypto.btcjpy.m1");
    assert_eq!(result["pip_size"], json!(1.0));
    assert_eq!(result["bars_evaluated"], json!(6));
    assert_eq!(result["live"]["minutes"], json!(0));
    // 100, 101, 103, 102, 99, 104 thousand: a peak at 103,000 and a valley at 99,000.
    let points: Vec<(&str, f64)> = result["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["side"].as_str().unwrap(), p["price"].as_f64().unwrap()))
        .collect();
    assert_eq!(points.len(), 2, "{points:?}");
    assert_eq!(points[0].0, "peak");
    assert!((points[0].1 - 103_000.0).abs() < 1e-6, "{points:?}");
    assert_eq!(points[1].0, "valley");
    assert!((points[1].1 - 99_000.0).abs() < 1e-6, "{points:?}");
    assert!(
        result["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note.as_str().unwrap().contains("crypto_bar_m1"))
    );
    // The middle does not move with the spread assumed.
    let wider = shapes(200.0);
    for (a, b) in result["points"]
        .as_array()
        .unwrap()
        .iter()
        .zip(wider["points"].as_array().unwrap())
    {
        assert!((a["price"].as_f64().unwrap() - b["price"].as_f64().unwrap()).abs() < 1e-6);
        assert_eq!(a["time"], b["time"]);
    }
}

/// `fx_trial_pairs` over crypto assets: one trial an asset, in the symbols' own order, each
/// under the query's spread and carry; a currency pair among them is refused.
#[test]
fn the_same_rules_are_tried_on_several_crypto_assets() {
    let pairs = |assets: Value| {
        let query = json!({
            "kind": "fx_trial_pairs", "assets": assets, "frame": "m1", "spread_bps": 20,
            "from": "2026-11-23", "to": "2026-11-24",
            "long": {"entry": "m.close > lag(m.close, 1)", "max_bars": 2},
            "slippage_bps": 0, "carry_bps_per_day": 4,
        });
        qrp_qql::fx_trial_pairs::compile(&query, &qrp_qql::fx_trial::compile)
    };
    let compiled = pairs(json!(["gmo.crypto.ethjpy.m1", "gmo.crypto.btcjpy.m1"])).unwrap();
    assert_eq!(
        compiled.canonical["assets"],
        json!(["gmo.crypto.btcjpy.m1", "gmo.crypto.ethjpy.m1"])
    );
    assert_eq!(compiled.canonical["spread_bps"], json!(20.0));
    assert_eq!(compiled.canonical["carry_bps_per_day"], json!(4.0));
    assert_eq!(compiled.trials.len(), 2);
    let assets: Vec<&Value> = compiled
        .trials
        .iter()
        .map(|t| &t.canonical["asset"])
        .collect();
    assert_eq!(assets, ["gmo.crypto.btcjpy.m1", "gmo.crypto.ethjpy.m1"]);
    // Each trial runs as the one-asset trial does (ETH/JPY holds no bar here).
    let (_root, view) = world();
    let results: Vec<Value> = compiled
        .trials
        .iter()
        .map(|trial| qrp_qql::fx_trial::run(&view, trial).unwrap())
        .collect();
    let together = qrp_qql::fx_trial_pairs::combine(&results);
    assert_eq!(
        together["summary"]["all"]["trades"],
        results[0]["summary"]["all"]["trades"]
    );
    assert_eq!(together["pairs"][1]["asset"], "gmo.crypto.ethjpy.m1");

    let error = pairs(json!(["gmo.crypto.btcjpy.m1", "gmo.fx.usdjpy.m1"]))
        .err()
        .expect("refused");
    assert_eq!(error.code, "QQL_INVALID_QUERY");
    assert!(
        error.message.contains("混ぜられません"),
        "{}",
        error.message
    );
    let error = pairs(json!(["gmo.crypto.dogejpy.m1"]))
        .err()
        .expect("refused");
    assert_eq!(error.code, "FX_ASSET_NOT_FOUND");
}

/// The bars are read a window at a time (the windows begin and end on bar beginnings); the
/// answer is the same whatever the window, over bars with gaps and for every frame.
#[test]
fn the_shapes_of_a_crypto_asset_do_not_depend_on_the_window_they_are_read_in() {
    let minutes: Vec<(i64, f64)> = (0..3000)
        .filter(|m| m % 7 != 3 && !(500..560).contains(m))
        .map(|m| {
            let m = m as f64;
            (
                m as i64,
                100_000.0 + ((m / 40.0).sin() * 3000.0 + (m / 9.0).sin() * 400.0).round(),
            )
        })
        .collect();
    let (_root, view) = world_of(&minutes);
    for frame in ["m1", "m5", "m15", "h1", "h4", "d1"] {
        let query = json!({
            "kind": "fx_shapes", "asset": "gmo.crypto.btcjpy.m1", "frame": frame,
            "spread_bps": 20, "from": "2026-11-23", "to": "2026-11-26", "k": 2, "k_wide": 4,
        });
        let compiled = qrp_qql::fx_shapes::compile(&query).unwrap();
        let tail = qrp_qql::fx_shapes::LiveTail::default();
        let expected = qrp_qql::fx_shapes::run(&view, &compiled).unwrap();
        assert!(expected["bars_evaluated"].as_u64().unwrap() > 0, "{frame}");
        for window in [1, 2, 3, 5, 64, 100_000] {
            assert_eq!(
                qrp_qql::fx_shapes::run_with_tail_in(&view, &compiled, tail, window).unwrap(),
                expected,
                "{frame} window {window}"
            );
        }
    }
}
