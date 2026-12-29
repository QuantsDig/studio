//! `fx_bars` over a small Data Plane of synthetic 1-minute bars: the rows are the frame's
//! bars of the period in Japan's time, the filters read the bar's own time, the summary is
//! of every bar that passed, and the result says what the view holds.

use qrp_data::{DataPlane, Date, FX_MINUTE_MICROS, FxBar, View};
use qrp_qql::fx::{compile, run};
use serde_json::{Value, json};
use tempfile::TempDir;

/// The first instant of minute `minute_of_day` of the UTC day `text`.
fn minute(text: &str, minute_of_day: i64) -> i64 {
    (i64::from(Date::parse(text).unwrap().0) * 1440 + minute_of_day) * FX_MINUTE_MICROS
}

fn bar(open_time: i64, level: f64) -> FxBar {
    FxBar {
        open_time,
        bid: [level, level + 0.02, level - 0.02, level + 0.01],
        ask: [level + 0.002, level + 0.022, level - 0.018, level + 0.012],
    }
}

/// USD/JPY, every minute of 2024-02-28 21:00 UTC (Thursday 06:00 in Japan) up to
/// 2024-03-01 21:00 UTC: Thursday 02-29 and Friday 03-01 of the 06:00 day. The level rises
/// by 0.001 a minute.
fn world() -> (TempDir, View, Vec<FxBar>) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let first = minute("2024-02-28", 21 * 60);
    let bars: Vec<FxBar> = (0..2 * 1440)
        .map(|m| bar(first + m * FX_MINUTE_MICROS, 150.0 + m as f64 * 0.001))
        .collect();
    let mut ingest = plane.ingest().unwrap();
    ingest.add_fx_bars("USD_JPY", &bars).unwrap();
    ingest.publish().unwrap();
    (root, plane.open_view().unwrap(), bars)
}

fn ask(view: &View, query: Value) -> Value {
    run(view, &compile(&query).unwrap()).unwrap()
}

fn column(result: &Value, name: &str) -> usize {
    result["columns"]
        .as_array()
        .unwrap()
        .iter()
        .position(|c| c == name)
        .unwrap()
}

#[test]
fn the_rows_are_the_frames_bars_of_the_period_in_japans_time() {
    let (_root, view, bars) = world();
    let result = ask(
        &view,
        json!({
            "kind": "fx_bars", "asset": "gmo.fx.usdjpy.m1", "frame": "h1",
            "from": "2024-02-29T06:00", "to": "2024-02-29T09:00",
        }),
    );
    assert_eq!(result["kind"], "fx_bars");
    assert_eq!(result["pair"], "USD_JPY");
    assert_eq!(result["bars_in_period"], 3);
    assert_eq!(result["total_rows"], 3);
    assert_eq!(result["truncated"], false);
    let rows = result["rows"].as_array().unwrap();
    let at = |name: &str| column(&result, name);
    assert_eq!(rows[0][at("t")], "2024-02-29T06:00+09:00");
    assert_eq!(rows[2][at("t")], "2024-02-29T08:00+09:00");
    // The first hour: opened by minute 0, closed by minute 59, 60 minutes in it.
    assert_eq!(rows[0][at("bid_open")], bars[0].bid[0]);
    assert_eq!(rows[0][at("bid_high")], bars[59].bid[1]);
    assert_eq!(rows[0][at("bid_low")], bars[0].bid[2]);
    assert_eq!(rows[0][at("ask_close")], bars[59].ask[3]);
    assert_eq!(rows[0][at("minutes")], 60);
    assert_eq!(rows[0][at("weekday")], 4);
    assert_eq!(rows[0][at("gotobi")], false);
    assert_eq!(rows[0][at("month_end")], true);
    let spread = rows[0][at("spread_close")].as_f64().unwrap();
    assert!((spread - 0.002).abs() < 1e-9, "{spread}");
    // What the view holds: the two days of the 06:00 day, every minute.
    assert_eq!(result["held"]["minutes"], 2880);
    assert_eq!(result["held"]["first_day"], "2024-02-29T06:00+09:00");
    assert_eq!(result["held"]["last_day"], "2024-03-01T06:00+09:00");
}

#[test]
fn a_day_begins_where_the_query_says() {
    let (_root, view, _) = world();
    let days = |start: Option<&str>| {
        let mut query = json!({
            "kind": "fx_bars", "asset": "gmo.fx.usdjpy.m1", "frame": "d1",
            "from": "2024-02-28", "to": "2024-03-03",
        });
        if let Some(start) = start {
            query["day_start"] = json!(start);
        }
        let result = ask(&view, query);
        let (t, minutes) = (column(&result, "t"), column(&result, "minutes"));
        result["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row[t].as_str().unwrap().to_owned(),
                    row[minutes].as_u64().unwrap(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        days(None),
        [
            ("2024-02-29T06:00+09:00".to_owned(), 1440),
            ("2024-03-01T06:00+09:00".to_owned(), 1440),
        ]
    );
    // A day beginning at 07:00: the first hour belongs to the day before.
    assert_eq!(
        days(Some("07:00")),
        [
            ("2024-02-28T07:00+09:00".to_owned(), 60),
            ("2024-02-29T07:00+09:00".to_owned(), 1440),
            ("2024-03-01T07:00+09:00".to_owned(), 1380),
        ]
    );
}

#[test]
fn the_filters_read_the_bars_own_time_and_the_summary_is_of_every_bar_that_passed() {
    let (_root, view, _) = world();
    // The 09:00 to 10:00 bars of 5 minutes on a Friday: twelve, of 03-01 only.
    let result = ask(
        &view,
        json!({
            "kind": "fx_bars", "asset": "gmo.fx.usdjpy.m1", "frame": "m5",
            "from": "2024-02-28", "to": "2024-03-03",
            "where": {"weekday": [5], "time_jst": ["09:00", "10:00"]},
            "limit": 5, "order": "desc",
        }),
    );
    assert_eq!(result["bars_in_period"], 576);
    assert_eq!(result["total_rows"], 12);
    assert_eq!(result["truncated"], true);
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0][column(&result, "t")], "2024-03-01T09:55+09:00");
    assert_eq!(rows[4][column(&result, "t")], "2024-03-01T09:35+09:00");
    // The summary counts the twelve, not the five shown.
    let summary = &result["summary"];
    assert_eq!(summary["bars"], 12);
    assert_eq!(summary["minutes"], 60);
    assert_eq!(summary["crossed"], 0);
    assert_eq!(summary["open_to_close_mid"]["up"], 12);
    assert_eq!(summary["open_to_close_mid"]["down"], 0);
    let spread = summary["spread_close"]["mean"].as_f64().unwrap();
    assert!((spread - 0.002).abs() < 1e-9, "{spread}");

    // Across midnight, and the month's last weekday only.
    let night = ask(
        &view,
        json!({
            "kind": "fx_bars", "asset": "gmo.fx.usdjpy.m1", "frame": "h1",
            "from": "2024-02-28", "to": "2024-03-03",
            "where": {"time_jst": ["23:00", "01:00"], "month_end": true},
        }),
    );
    let t = column(&night, "t");
    let times: Vec<&str> = night["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row[t].as_str().unwrap())
        .collect();
    assert_eq!(times, ["2024-02-29T23:00+09:00"]);
}

#[test]
fn a_period_outside_the_data_is_empty_and_says_what_is_held() {
    let (_root, view, _) = world();
    let result = ask(
        &view,
        json!({
            "kind": "fx_bars", "asset": "gmo.fx.usdjpy.m1", "frame": "m1",
            "from": "2025-01-01", "to": "2025-01-02",
        }),
    );
    assert_eq!(result["rows"], json!([]));
    assert_eq!(result["summary"]["bars"], 0);
    assert_eq!(result["held"]["minutes"], 2880);
    // A pair with no bars at all holds nothing.
    let other = ask(
        &view,
        json!({
            "kind": "fx_bars", "asset": "gmo.fx.eurusd.m1", "frame": "m1",
            "from": "2024-02-28", "to": "2024-03-03",
        }),
    );
    assert_eq!(other["held"], Value::Null);
}
