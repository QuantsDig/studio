//! `fx_search` over a small Data Plane of synthetic 1-minute bars: the columns are DSL
//! expressions over the frame's bars, the rows are the bars of the period where the condition
//! is true, the measures are what the price did after the bar, and nothing a row is chosen by
//! may read them.

use qrp_data::{DataPlane, Date, FX_MINUTE_MICROS, FxBar, FxBars, FxFrame, View};
use qrp_qql::fx_search::{compile, run};
use serde_json::{Value, json};
use tempfile::TempDir;

/// The first instant of minute `minute_of_day` of the UTC day `text`.
fn minute(text: &str, minute_of_day: i64) -> i64 {
    (i64::from(Date::parse(text).unwrap().0) * 1440 + minute_of_day) * FX_MINUTE_MICROS
}

/// USD/JPY, every minute of 2024-02-28 21:00 UTC (Thursday 06:00 in Japan) up to
/// 2024-03-01 21:00 UTC: Thursday 02-29 and Friday 03-01 of the 06:00 day. The level swings,
/// and the ASK is 0.004 above the BID.
fn world() -> (TempDir, View) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let first = minute("2024-02-28", 21 * 60);
    let level = |m: i64| 150.0 + ((m as f64 / 97.0).sin() * 500.0).round() / 1000.0;
    let bars: Vec<FxBar> = (0..2 * 1440)
        .map(|m| {
            let (open, close) = (level(m), level(m + 1));
            let (high, low) = (open.max(close) + 0.003, open.min(close) - 0.003);
            FxBar {
                open_time: first + m * FX_MINUTE_MICROS,
                bid: [open, high, low, close],
                ask: [open + 0.004, high + 0.004, low + 0.004, close + 0.004],
            }
        })
        .collect();
    let mut ingest = plane.ingest().unwrap();
    ingest.add_fx_bars("USD_JPY", &bars).unwrap();
    ingest.publish().unwrap();
    (root, plane.open_view().unwrap())
}

/// The 15-minute bars of the whole world, the day beginning at 06:00 in Japan.
fn m15(view: &View) -> FxBars {
    view.fx_bars(
        "USD_JPY",
        FxFrame::M15,
        i64::MIN,
        i64::MAX,
        21 * 60 * FX_MINUTE_MICROS,
    )
}

fn base(change: &dyn Fn(&mut Value)) -> Value {
    let mut query = json!({
        "kind": "fx_search", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
        "from": "2024-02-29T06:00", "to": "2024-03-02T06:00",
    });
    change(&mut query);
    query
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
        .unwrap_or_else(|| panic!("no column {name}"))
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * b.abs().max(1.0)
}

#[test]
fn the_rows_are_the_bars_where_the_condition_is_true_with_the_expressions_as_columns() {
    let (_root, view) = world();
    let bars = m15(&view);
    assert_eq!(bars.len(), 192);
    let mid = |i: usize| (bars.bid[3][i] + bars.ask[3][i]) / 2.0;
    let query = base(&|q| {
        q["let"] =
            json!({"ma": "rolling_mean(m.close, 3)", "above": "m.close > ma", "hour": "m.hour"});
        q["where"] = json!("above");
        q["limit"] = json!(5000);
    });
    let result = ask(&view, query.clone());
    assert_eq!(result["kind"], "fx_search");
    assert_eq!(result["columns"], json!(["t", "above", "hour", "ma"]));
    assert_eq!(result["bars_in_period"], 192);
    assert_eq!(result["bars_evaluated"], 192);
    // The first two bars have no 3-bar mean yet: unknown, not false.
    assert_eq!(result["unknown_rows"], 2);
    let expected: Vec<usize> = (2..192)
        .filter(|&i| mid(i) > (mid(i) + mid(i - 1) + mid(i - 2)) / 3.0)
        .collect();
    assert!(expected.len() > 20 && expected.len() < 170);
    assert_eq!(result["total_rows"], expected.len());
    assert_eq!(result["truncated"], false);
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), expected.len());
    for (row, &i) in rows.iter().zip(&expected) {
        let ma = (mid(i) + mid(i - 1) + mid(i - 2)) / 3.0;
        assert!(close(row[column(&result, "ma")].as_f64().unwrap(), ma));
        assert_eq!(row[column(&result, "above")], true);
        // 06:00 in Japan is bar 0; four bars an hour.
        assert_eq!(
            row[column(&result, "hour")].as_f64(),
            Some(((6 + i / 4) % 24) as f64)
        );
    }
    assert!(rows[0][0].as_str().unwrap().starts_with("2024-02-29T"));

    // A later period gives the same values for its bars: the expressions are evaluated over
    // every bar the view holds, not from the period's first bar.
    let later = ask(
        &view,
        base(&|q| {
            q["let"] = query["let"].clone();
            q["where"] = json!("above");
            q["limit"] = json!(5000);
            q["from"] = json!("2024-03-01T06:00");
        }),
    );
    assert_eq!(later["bars_in_period"], 96);
    assert_eq!(later["unknown_rows"], 0);
    let tail: Vec<&Value> = rows
        .iter()
        .filter(|r| r[0].as_str().unwrap() >= "2024-03-01T06:00")
        .collect();
    assert_eq!(
        later["rows"].as_array().unwrap().iter().collect::<Vec<_>>(),
        tail
    );

    // The newest first, cut at the limit.
    let newest = ask(
        &view,
        base(&|q| {
            q["let"] = query["let"].clone();
            q["where"] = json!("above");
            q["limit"] = json!(3);
            q["order"] = json!("desc");
        }),
    );
    assert_eq!(newest["truncated"], true);
    assert_eq!(
        newest["rows"][0],
        *rows.last().unwrap(),
        "the last bar that passed comes first"
    );
}

#[test]
fn a_measure_is_what_the_price_did_after_the_bar_and_only_the_aggregations_read_it() {
    let (_root, view) = world();
    let bars = m15(&view);
    let n = bars.len();
    let h = 4;
    let mid = |value: usize, i: usize| (bars.bid[value][i] + bars.ask[value][i]) / 2.0;
    let result = ask(
        &view,
        base(&|q| {
            q["measure"] = json!({
                "r": "fwd_return(4)", "long": "fwd_return(4, long)", "short": "fwd_return(4, short)",
                "up": "fwd_max_return(4)", "down": "fwd_min_return(4)",
            });
            q["group_by"] = json!(["hour(time)"]);
            q["agg"] = json!({
                "n": "count()", "days": "days()", "known": "known(r)", "mean": "mean(r)",
                "win": "win(r)", "long": "mean(long)", "short": "mean(short)",
                "best": "max(up)", "worst": "min(down)", "median": "median(r)",
                "cost": "mean(r - long)", "sd": "std(r)",
            });
        }),
    );
    assert_eq!(result["total_rows"], n);
    assert_eq!(result["total_groups"], 24);
    assert_eq!(result["horizon"], 4);
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 24);
    let at = |name: &str| column(&result, name);
    for row in rows {
        let hour = row[at("hour(time)")].as_u64().unwrap() as usize;
        // The hour's bars: four on each of the two days.
        let members: Vec<usize> = (0..n).filter(|i| (6 + i / 4) % 24 == hour).collect();
        assert_eq!(row[at("n")], 8);
        assert_eq!(row[at("days")], 2);
        // The bar is decided at its close, entered at the next bar's open and left at the
        // close four bars after it; the last four bars of the data have no such close.
        let known: Vec<usize> = members.iter().copied().filter(|i| i + h < n).collect();
        assert_eq!(row[at("known")], known.len());
        let value =
            |f: &dyn Fn(usize) -> f64| -> Vec<f64> { known.iter().map(|&i| f(i)).collect() };
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        let r = value(&|i| mid(3, i + h) / mid(0, i + 1) - 1.0);
        let long = value(&|i| bars.bid[3][i + h] / bars.ask[0][i + 1] - 1.0);
        let short = value(&|i| 1.0 - bars.ask[3][i + h] / bars.bid[0][i + 1]);
        let up = value(&|i| {
            (i + 1..=i + h).map(|j| mid(1, j)).fold(f64::MIN, f64::max) / mid(0, i + 1) - 1.0
        });
        let down = value(&|i| {
            (i + 1..=i + h).map(|j| mid(2, j)).fold(f64::MAX, f64::min) / mid(0, i + 1) - 1.0
        });
        let number = |name: &str| row[at(name)].as_f64().unwrap();
        assert!(close(number("mean"), mean(&r)), "hour {hour}");
        assert!(close(number("long"), mean(&long)));
        assert!(close(number("short"), mean(&short)));
        assert!(close(
            number("best"),
            up.iter().copied().fold(f64::MIN, f64::max)
        ));
        assert!(close(
            number("worst"),
            down.iter().copied().fold(f64::MAX, f64::min)
        ));
        assert!(close(
            number("win"),
            r.iter().filter(|v| **v > 0.0).count() as f64 / r.len() as f64
        ));
        let mut sorted = r.clone();
        sorted.sort_by(f64::total_cmp);
        let half = (sorted.len() - 1) as f64 / 2.0;
        let median = (sorted[half.floor() as usize] + sorted[half.ceil() as usize]) / 2.0;
        assert!(close(number("median"), median));
        let sd =
            (r.iter().map(|v| (v - mean(&r)).powi(2)).sum::<f64>() / (r.len() - 1) as f64).sqrt();
        assert!(close(number("sd"), sd));
        // Buying at the ASK and selling at the BID costs the spread both ways; so does the
        // other direction.
        assert!(number("cost") > 0.0);
        assert!(number("long") + number("short") < 0.0);
    }

    // Without a key: one row of the whole period; a condition's regime splits it.
    let whole = ask(
        &view,
        base(&|q| {
            q["measure"] = json!({"r": "fwd_return(1)"});
            q["agg"] = json!({"n": "count()", "known": "known(r)"});
        }),
    );
    assert_eq!(whole["rows"], json!([[n - 1, n]]));
    let regimes = ask(
        &view,
        base(&|q| {
            q["let"] = json!({"ma": "rolling_mean(m.close, 3)"});
            q["group_by"] = json!(["regime(m.close > ma)", "key(m.weekday)"]);
            q["agg"] = json!({"n": "count()"});
        }),
    );
    let rows = regimes["rows"].as_array().unwrap();
    // Unknown (the first two bars, Thursday), then false and true on Thursday (4), Friday (5)
    // and the Saturday morning the Friday's day ends in (6).
    assert_eq!(rows[0], json!([null, 4, 2]));
    let keys: Vec<Value> = rows[1..].iter().map(|r| json!([r[0], r[1]])).collect();
    assert_eq!(
        keys,
        [false, true]
            .iter()
            .flat_map(|c| [4, 5, 6].map(|d| json!([c, d])))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        rows.iter().map(|r| r[2].as_u64().unwrap()).sum::<u64>(),
        n as u64
    );
}

#[test]
fn what_reads_after_the_bar_or_is_not_of_the_bars_is_refused() {
    let refused = |change: &dyn Fn(&mut Value)| compile(&base(change)).err().map(|e| e.code);
    assert!(compile(&base(&|_| {})).is_ok());
    // A measure is read by the aggregations only.
    assert_eq!(
        refused(&|q| {
            q["measure"] = json!({"r": "fwd_return(4)"});
            q["where"] = json!("r > 0");
            q["agg"] = json!({"n": "count()"});
        }),
        Some("QQL_LOOKAHEAD")
    );
    assert_eq!(
        refused(&|q| q["let"] = json!({"x": "fwd_return(4)"})),
        Some("QQL_LOOKAHEAD")
    );
    assert_eq!(
        refused(&|q| {
            q["measure"] = json!({"r": "fwd_return(4)"});
            q["group_by"] = json!(["key(r)"]);
            q["agg"] = json!({"n": "count()"});
        }),
        Some("QQL_LOOKAHEAD")
    );
    assert_eq!(
        refused(&|q| q["measure"] = json!({"r": "fwd_return(4)"})),
        Some("QQL_LOOKAHEAD")
    );
    // The bars of a pair are one series: nothing across instruments, no other input.
    assert_eq!(
        refused(&|q| q["let"] = json!({"x": "rank(m.close)"})),
        Some("DSL_FX_UNSUPPORTED")
    );
    assert_eq!(
        refused(&|q| q["let"] = json!({"x": "s.close"})),
        Some("DSL_UNKNOWN_NAME")
    );
    assert_eq!(
        refused(&|q| q["where"] = json!("m.close")),
        Some("QQL_INVALID_EXPRESSION")
    );
    assert_eq!(
        refused(&|q| {
            q["group_by"] = json!(["key(m.gotobi)"]);
            q["agg"] = json!({"n": "count()"});
        }),
        Some("QQL_INVALID_EXPRESSION")
    );
    assert_eq!(
        refused(&|q| {
            q["group_by"] = json!(["code"]);
            q["agg"] = json!({"n": "count()"});
        }),
        Some("QQL_INVALID_GROUP_BY")
    );
    assert_eq!(
        refused(&|q| q["group_by"] = json!(["date"])),
        Some("QQL_INVALID_QUERY")
    );
    assert_eq!(
        refused(&|q| {
            q["let"] = json!({"x": "m.close"});
            q["agg"] = json!({"t": "daily_mean(x)"});
        }),
        Some("QQL_INVALID_EXPRESSION")
    );
    assert_eq!(
        refused(&|q| q["let"] = json!({"a": "b + 1", "b": "a + 1"})),
        Some("QQL_LET_CYCLE")
    );
    for name in ["date", "m", "1x"] {
        assert_eq!(
            refused(&|q| q["let"] = json!({name: "m.close"})),
            Some("QQL_INVALID_QUERY"),
            "{name}"
        );
    }
    assert_eq!(
        refused(&|q| q["asset"] = json!("jquants.equity")),
        Some("QQL_INVALID_QUERY")
    );
    assert_eq!(
        refused(&|q| q["universe"] = json!("all")),
        Some("QQL_INVALID_QUERY")
    );
}

/// A `group_by` entry with nothing in its parentheses is told so, with what goes there; the
/// examples the refusals give are queries that run.
#[test]
fn an_empty_group_by_key_says_what_goes_inside_it() {
    let (_dir, view) = world();
    for (key, example) in [
        ("key()", "key(m.weekday)"),
        ("key( )", "key(m.weekday)"),
        ("regime()", "regime(m.close > m.open)"),
    ] {
        let error = compile(&base(&|q| {
            q["group_by"] = json!([key]);
            q["agg"] = json!({"n": "count()"});
        }))
        .err()
        .unwrap();
        assert_eq!(error.code, "QQL_INVALID_GROUP_BY", "{key}");
        let said = error.to_string();
        assert!(said.contains("の中が空です"), "{said}");
        assert!(said.contains(example), "{said}");
        ask(
            &view,
            base(&|q| {
                q["group_by"] = json!([example]);
                q["agg"] = json!({"n": "count()"});
            }),
        );
    }
}

#[test]
fn a_query_is_written_out_with_its_defaults_and_compiles_to_itself() {
    let query = compile(&base(&|q| {
        q["let"] = json!({"ma": " rolling_mean(m.close, 20) "});
        q["where"] = json!("m.close > ma & m.hour == 9");
        q["measure"] = json!({"r": "fwd_return(12, long)"});
        q["group_by"] = json!(["month(date)"]);
        q["agg"] = json!({"mean": "mean(r)"});
    }))
    .unwrap();
    assert_eq!(
        query.canonical,
        json!({
            "kind": "fx_search", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
            "from": "2024-02-29T06:00+09:00", "to": "2024-03-02T06:00+09:00",
            "day_start": "06:00",
            "let": {"ma": "rolling_mean(m.close, 20)"},
            "where": "m.close > ma & m.hour == 9",
            "measure": {"r": "fwd_return(12, long)"},
            "group_by": ["month(date)"],
            "agg": {"mean": "mean(r)"},
            "limit": 100, "order": "asc",
        })
    );
    let again = compile(&query.canonical).unwrap();
    assert_eq!((&again.id, &again.canonical), (&query.id, &query.canonical));
    assert!(qrp_qql::is_query_id(&query.id));
    assert!(qrp_qql::fx::is_fx(&query.canonical));
}

#[test]
fn a_pair_without_bars_answers_with_no_rows() {
    let (_root, view) = world();
    let result = ask(
        &view,
        base(&|q| {
            q["asset"] = json!("gmo.fx.eurusd.m1");
            q["let"] = json!({"x": "ema(m.close, 5, start=first)"});
        }),
    );
    assert_eq!(result["total_rows"], 0);
    assert_eq!(result["rows"], json!([]));
    assert_eq!(result["held"], Value::Null);
}

/// A price as a count of 1e-7 when it is a decimal of at most seven digits, which its shortest
/// text (the one that reads back as the same `f64`) says: the way the engine's exact means
/// recognize a price, worked out here from the text, apart from the engine's arithmetic (旧番号 1384).
fn decimal_count(v: f64) -> Option<i64> {
    let text = format!("{v}");
    if text.contains(['e', 'E']) {
        return None;
    }
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    if fraction.len() > 7 {
        return None;
    }
    format!("{whole}{fraction:0<7}").parse().ok()
}

/// The mean of values as the engine gives it: where every one is a decimal of at most seven
/// digits, the `f64` nearest to the decimal mean (the sum of the counts over the number of them
/// and 1e7); else the plain `sum / n` (what the two prices of a middle, or two middles, sum to
/// in either order).
fn mean_of(values: &[f64]) -> f64 {
    let counts: Option<Vec<i64>> = values.iter().map(|v| decimal_count(*v)).collect();
    match counts {
        Some(counts) if counts.iter().sum::<i64>() != 0 => {
            counts.iter().sum::<i64>() as f64 / (values.len() as f64 * 1e7)
        }
        _ => values.iter().sum::<f64>() / values.len() as f64,
    }
}

/// A longer frame is read by its name: a bar reads the last of the frame's bars that has
/// ended by its own end, and a window over the frame counts the frame's bars.
#[test]
fn a_longer_frame_is_read_at_its_last_bar_that_has_ended() {
    let (_root, view) = world();
    let bars = m15(&view);
    let mid = |i: usize| mean_of(&[bars.bid[3][i], bars.ask[3][i]]);
    // The close of the hour `h` (four bars of 15 minutes, counted from 06:00).
    let hour = |h: usize| mid(4 * h + 3);
    let result = ask(
        &view,
        base(&|q| {
            q["let"] = json!({
                "hc": "h1.close",
                "hma": "rolling_mean(h1.close, 3)",
                "over": "m.close > h1.close",
                "dh": "d1.high",
            });
            q["limit"] = json!(5000);
        }),
    );
    assert_eq!(result["columns"], json!(["t", "dh", "hc", "hma", "over"]));
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 192);
    let at = |i: usize, name: &str| rows[i][column(&result, name)].clone();
    let day_high = (0..96)
        .map(|i| (bars.bid[1][i] + bars.ask[1][i]) / 2.0)
        .fold(f64::MIN, f64::max);
    for i in 0..192 {
        // Hours ended by the end of bar `i`: the bar that ends an hour reads that hour.
        let ended = (i + 1) / 4;
        if ended == 0 {
            assert_eq!(at(i, "hc"), Value::Null, "{i}");
            assert_eq!(at(i, "over"), Value::Null, "{i}");
        } else {
            assert_eq!(at(i, "hc").as_f64(), Some(hour(ended - 1)), "{i}");
            assert_eq!(at(i, "over"), mid(i) > hour(ended - 1), "{i}");
        }
        if ended >= 3 {
            let mean = (hour(ended - 1) + hour(ended - 2) + hour(ended - 3)) / 3.0;
            assert!(close(at(i, "hma").as_f64().unwrap(), mean), "{i}");
        } else {
            assert_eq!(at(i, "hma"), Value::Null, "{i}");
        }
        // The first day's bar ends with bar 95; the second day's is the last one, read only
        // by the bar that ends it.
        match i {
            0..95 => assert_eq!(at(i, "dh"), Value::Null, "{i}"),
            95..191 => assert_eq!(at(i, "dh").as_f64(), Some(day_high), "{i}"),
            _ => assert!(at(i, "dh").as_f64().unwrap() > 0.0),
        }
    }
    // A frame that is not longer than the bars' own is refused, with the reason.
    for (frame, name) in [("m15", "m15"), ("m15", "m5"), ("h4", "h1")] {
        let error = compile(&base(&|q| {
            q["frame"] = json!(frame);
            q["let"] = json!({"x": format!("{name}.close")});
        }))
        .err()
        .unwrap();
        assert_eq!(error.code, "QQL_INVALID_QUERY", "{frame} {name}");
        assert!(error.message.contains("より長い足"), "{}", error.message);
    }
    // A name that is no frame is the unknown name it was.
    assert!(compile(&base(&|q| q["let"] = json!({"x": "w1.close"}))).is_err());
}

/// The swing points of a longer frame are those of the frame's own bars, read at the last of
/// them that has ended.
#[test]
fn the_swing_points_of_a_longer_frame_are_read_from_its_own_bars() {
    let (_root, view) = world();
    let lets = json!({
        "p": "swing_price(m.high, m.low, 2)",
        "side": "swing_side(m.high, m.low, 2)",
        "ago": "swing_bars(m.high, m.low, 2)",
        "event": "swing_event(m.high, m.low, 2)",
        "open": "swing_open(m.high, m.low, 2)",
    });
    let hourly = ask(
        &view,
        base(&|q| {
            q["frame"] = json!("h1");
            q["let"] = lets.clone();
            q["limit"] = json!(5000);
        }),
    );
    let upper: Value = serde_json::from_str(
        &lets
            .to_string()
            .replace("m.high", "h1.high")
            .replace("m.low", "h1.low"),
    )
    .unwrap();
    let quarter = ask(
        &view,
        base(&|q| {
            q["let"] = upper.clone();
            q["limit"] = json!(5000);
        }),
    );
    assert_eq!(hourly["columns"], quarter["columns"]);
    let (hours, quarters) = (
        hourly["rows"].as_array().unwrap(),
        quarter["rows"].as_array().unwrap(),
    );
    assert_eq!((hours.len(), quarters.len()), (48, 192));
    let mut points = 0;
    for (i, row) in quarters.iter().enumerate() {
        match (i + 1) / 4 {
            0 => assert_eq!(row[column(&quarter, "event")], Value::Null),
            ended => {
                // Every column but the time is the hour's.
                assert_eq!(
                    row.as_array().unwrap()[1..],
                    hours[ended - 1].as_array().unwrap()[1..]
                );
                points += usize::from(row[column(&quarter, "p")].is_number());
            }
        }
    }
    assert!(points > 100, "{points}");
}

/// The nearest shape of the past is a column like any other: at a bar, the one bar whose two
/// closes are nearest and whose two bars after are over before the bar.
#[test]
fn the_nearest_shape_of_the_past_is_a_column() {
    let (_root, view) = world();
    let bars = m15(&view);
    let mid = |i: usize| (bars.bid[3][i] + bars.ask[3][i]) / 2.0;
    let result = ask(
        &view,
        base(&|q| {
            q["let"] = json!({
                "after": "knn_embed(m.close, m.close, 2, 1, 2, 1, 20)",
                "found": "knn_count(m.close, m.close, 2, 1, 2, 1, 20)",
            });
            q["limit"] = json!(5000);
        }),
    );
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 192);
    for (i, row) in rows.iter().enumerate() {
        let nearest = (i.saturating_sub(20).max(1)..i.saturating_sub(2))
            .map(|u| {
                let apart = (mid(i) - mid(u)).powi(2) + (mid(i - 1) - mid(u - 1)).powi(2);
                (apart, u)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        match nearest {
            Some((_, u)) => {
                assert!(u + 2 < i);
                let after = row[column(&result, "after")].as_f64().unwrap();
                assert!(close(1.0 + after, mid(u + 2) / mid(u)), "{i}");
                assert_eq!(row[column(&result, "found")].as_f64(), Some(1.0), "{i}");
            }
            None => {
                assert!(i < 4, "{i}");
                assert_eq!(row[column(&result, "after")], Value::Null, "{i}");
            }
        }
    }
}

/// The lines of an Ichimoku chart are written with the window functions: the cloud a bar
/// reads is the one worked out 25 bars before it (drawn 26 bars ahead, counting that bar),
/// so nothing after the bar is read.
#[test]
fn the_ichimoku_lines_are_written_with_the_window_functions() {
    let (_root, view) = world();
    let bars = m15(&view);
    let (high, low) = (
        |i: usize| (bars.bid[1][i] + bars.ask[1][i]) / 2.0,
        |i: usize| (bars.bid[2][i] + bars.ask[2][i]) / 2.0,
    );
    let middle = |end: usize, w: usize| {
        let span = end + 1 - w..=end;
        (span.clone().map(high).fold(f64::MIN, f64::max) + span.map(low).fold(f64::MAX, f64::min))
            / 2.0
    };
    let result = ask(
        &view,
        base(&|q| {
            q["let"] = json!({
                "tenkan": "(rolling_max(m.high, 9) + rolling_min(m.low, 9)) / 2",
                "kijun": "(rolling_max(m.high, 26) + rolling_min(m.low, 26)) / 2",
                "span1": "lag((tenkan + kijun) / 2, 25)",
                "span2": "lag((rolling_max(m.high, 52) + rolling_min(m.low, 52)) / 2, 25)",
                "chikou": "m.close - lag(m.close, 25)",
            });
            q["limit"] = json!(5000);
        }),
    );
    let rows = result["rows"].as_array().unwrap();
    let at = |i: usize, name: &str| rows[i][column(&result, name)].as_f64();
    for i in 0..192 {
        assert_eq!(at(i, "tenkan").is_some(), i >= 8, "{i}");
        if i >= 8 {
            assert!(close(at(i, "tenkan").unwrap(), middle(i, 9)));
        }
        if i >= 25 {
            assert!(close(at(i, "kijun").unwrap(), middle(i, 26)));
        }
        assert_eq!(at(i, "span1").is_some(), i >= 50, "{i}");
        if i >= 50 {
            let expected = (middle(i - 25, 9) + middle(i - 25, 26)) / 2.0;
            assert!(close(at(i, "span1").unwrap(), expected));
        }
        assert_eq!(at(i, "span2").is_some(), i >= 76, "{i}");
        if i >= 76 {
            assert!(close(at(i, "span2").unwrap(), middle(i - 25, 52)));
        }
    }
}

/// Another pair is read by its name (`eurusd.close`), in the frame of the bars: a bar reads
/// the pair's bar of the same time, the last before it where the pair has none, and nothing
/// before the pair's first.
#[test]
fn another_pair_is_read_at_its_bar_of_the_same_time() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let first = minute("2024-02-28", 21 * 60);
    let bars = |level: &dyn Fn(i64) -> f64, which: &dyn Fn(i64) -> bool| -> Vec<FxBar> {
        (0..2 * 1440)
            .filter(|m| which(*m))
            .map(|m| {
                let (open, close) = (level(m), level(m + 1));
                let (high, low) = (open.max(close) + 0.003, open.min(close) - 0.003);
                FxBar {
                    open_time: first + m * FX_MINUTE_MICROS,
                    bid: [open, high, low, close],
                    ask: [open + 0.004, high + 0.004, low + 0.004, close + 0.004],
                }
            })
            .collect()
    };
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_fx_bars(
            "USD_JPY",
            &bars(
                &|m| 150.0 + ((m as f64 / 97.0).sin() * 500.0).round() / 1000.0,
                &|_| true,
            ),
        )
        .unwrap();
    // EUR/USD begins at bar 2 and has no minutes of the bars 20..=22.
    let there = |bar: i64| bar >= 2 && !(20..=22).contains(&bar);
    ingest
        .add_fx_bars(
            "EUR_USD",
            &bars(
                &|m| 1.1 + ((m as f64 / 61.0).cos() * 500.0).round() / 100_000.0,
                &|m| there(m / 15),
            ),
        )
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    let day_start = 21 * 60 * FX_MINUTE_MICROS;
    let pair = view.fx_bars("EUR_USD", FxFrame::M15, i64::MIN, i64::MAX, day_start);
    let usd = m15(&view);
    let mid = |bars: &FxBars, i: usize| (bars.bid[3][i] + bars.ask[3][i]) / 2.0;
    let result = ask(
        &view,
        base(&|q| {
            q["let"] = json!({
                "ec": "eurusd.close",
                "fresh": "eurusd.is_new",
                "gap": "m.close / lag(m.close, 1) - eurusd.close / lag(eurusd.close, 1)",
                "own": "usdjpy.close - m.close",
            });
            q["limit"] = json!(5000);
        }),
    );
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 192);
    let at = |i: usize, name: &str| rows[i][column(&result, name)].clone();
    for i in 0..192usize {
        // The pair's bar that begins no later than bar `i`.
        let read = pair
            .open_times
            .partition_point(|t| *t <= usd.open_times[i])
            .checked_sub(1);
        match read {
            None => {
                assert_eq!(at(i, "ec"), Value::Null, "{i}");
                assert_eq!(at(i, "fresh"), false, "{i}");
            }
            Some(bar) => {
                assert_eq!(at(i, "ec").as_f64(), Some(mid(&pair, bar)), "{i}");
                assert_eq!(at(i, "fresh"), there(i as i64), "{i}");
                // Never a bar that begins after bar `i`.
                assert!(pair.open_times[bar] <= usd.open_times[i]);
            }
        }
        // The pair of the bars read by its name is the bars themselves.
        assert_eq!(at(i, "own").as_f64(), Some(0.0), "{i}");
        // Each side's window counts its own bars; they meet at the bars of the frame.
        if let Some(bar) = read.filter(|bar| *bar >= 1 && i >= 1) {
            let gap = mid(&usd, i) / mid(&usd, i - 1) - mid(&pair, bar) / mid(&pair, bar - 1);
            assert!(close(at(i, "gap").as_f64().unwrap(), gap), "{i}");
        }
    }
    // A pair the view holds no bars of is unknown at every bar.
    let none = ask(&view, base(&|q| q["let"] = json!({"x": "gbpusd.close"})));
    assert!(
        none["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row[column(&none, "x")] == Value::Null)
    );
    // A name that is no pair is the unknown name it was.
    assert!(compile(&base(&|q| q["let"] = json!({"x": "eurxyz.close"}))).is_err());
}

/// The columns of the expressions are held from the period's first bar on only; what reads
/// every bar since the first (`ema`), the last bars (`rolling_std`, `lag`), a group and an
/// aggregation give the same answer as the bars of that period in a search of every bar.
#[test]
fn a_later_period_answers_as_its_bars_of_the_whole_search_do() {
    let (_root, view) = world();
    let lets = json!({
        "e": "ema(m.close, 7, start=first)",
        "s": "rolling_std(m.close, 5)",
        "up": "m.close > lag(e, 2)",
        "hour": "m.hour",
    });
    let rows_of = |from: &str| {
        ask(
            &view,
            base(&|q| {
                q["let"] = lets.clone();
                q["where"] = json!("up");
                q["limit"] = json!(5000);
                q["from"] = json!(from);
            }),
        )
    };
    let (whole, later) = (rows_of("2024-02-29T06:00"), rows_of("2024-03-01T06:00"));
    let tail: Vec<&Value> = whole["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r[0].as_str().unwrap() >= "2024-03-01T06:00")
        .collect();
    assert!(tail.len() > 10);
    assert_eq!(
        later["rows"].as_array().unwrap().iter().collect::<Vec<_>>(),
        tail
    );

    // Grouped by the hour, the later day's groups are those of a search of both days that
    // keeps the later day's bars only (the 96 bars from bar 96 on).
    let grouped = |change: &dyn Fn(&mut Value)| {
        ask(
            &view,
            base(&|q| {
                q["let"] = lets.clone();
                q["measure"] = json!({"f": "fwd_return(4, long)"});
                q["group_by"] = json!(["key(hour)"]);
                q["agg"] = json!({"n": "count()", "f": "mean(f)", "s": "mean(s)"});
                change(q);
            }),
        )
    };
    let by_period = grouped(&|q| {
        q["where"] = json!("up");
        q["from"] = json!("2024-03-01T06:00");
    });
    let by_condition = grouped(&|q| {
        q["let"]["late"] = json!("up & cumulative_sum(m.close * 0 + 1, start=first) > 96");
        q["where"] = json!("late");
    });
    assert!(by_period["rows"].as_array().unwrap().len() > 5);
    assert_eq!(by_period["rows"], by_condition["rows"]);
}
