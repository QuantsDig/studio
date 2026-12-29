//! `fx_trial` over a small Data Plane of synthetic 1-minute bars: the rules are DSL
//! conditions over the frame's bars, a decision fills at the next bar's open (a buy at the
//! ASK, a sell at the BID), and the result is the trades and their plain numbers by side.

use qrp_data::{DataPlane, Date, FX_MINUTE_MICROS, FxBar, FxBars, FxFrame, View};
use qrp_qql::fx_trial::{
    Call, HighLowTimes, Tails, briefs, calls, calls_resumed, calls_resumed_timed, calls_with_tail,
    compile, day, day_with_times, resume_point, run, run_with_times,
};
use serde_json::{Value, json};
use tempfile::TempDir;

/// USD/JPY, every minute of 2024-02-28 21:00 UTC (Thursday 06:00 in Japan) for two days.
/// The level swings, and the ASK is 0.004 above the BID.
fn world() -> (TempDir, View) {
    world_of(2 * 1440)
}

/// The same bars, the first `minutes` of them.
fn world_of(minutes: i64) -> (TempDir, View) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let bars = minute_bars(0..minutes);
    let mut ingest = plane.ingest().unwrap();
    ingest.add_fx_bars("USD_JPY", &bars).unwrap();
    ingest.publish().unwrap();
    (root, plane.open_view().unwrap())
}

/// The minutes `which` of the world's bars.
fn minute_bars(which: std::ops::Range<i64>) -> Vec<FxBar> {
    let first =
        (i64::from(Date::parse("2024-02-28").unwrap().0) * 1440 + 21 * 60) * FX_MINUTE_MICROS;
    let level = |m: i64| 150.0 + ((m as f64 / 97.0).sin() * 500.0).round() / 1000.0;
    which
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
}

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
        "kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
        "from": "2024-02-29T06:00", "to": "2024-03-02T06:00",
        "long": {"entry": "m.minute_of_day == 540", "max_bars": 4},
        "slippage_bps": 0,
    });
    change(&mut query);
    query
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-12 * b.abs().max(1.0)
}

#[test]
fn a_decision_fills_at_the_next_open_a_buy_at_the_ask_and_a_sell_at_the_bid() {
    let (_root, view) = world();
    let bars = m15(&view);
    // 06:00 in Japan is bar 0: the 09:00 bars are 12 and 108.
    let result = run(
        &view,
        &compile(&base(&|q| {
            // The short side sells at 15:00 and buys back when the close is under its mean.
            q["let"] = json!({"ma": "rolling_mean(m.close, 4)"});
            q["short"] =
                json!({"entry": "m.minute_of_day == 900", "exit": "m.close < ma", "max_bars": 8});
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(result["kind"], "fx_trial");
    assert_eq!(result["bars_in_period"], 192);
    assert_eq!(result["total_rows"], 4);
    let rows = result["rows"].as_array().unwrap();
    let longs: Vec<&Value> = rows.iter().filter(|r| r[1] == "long").collect();
    assert_eq!(longs.len(), 2);
    for (row, decided) in longs.iter().zip([12usize, 108]) {
        // Bought at the open of the bar after 09:00, held four bars, sold at the next open.
        let (entry, exit) = (decided + 1, decided + 5);
        assert_eq!(row[0].as_str().unwrap()[11..16], *"09:15");
        assert_eq!(row[3].as_str().unwrap()[11..16], *"10:15");
        assert_eq!(row[2].as_f64().unwrap(), bars.ask[0][entry]);
        assert_eq!(row[4].as_f64().unwrap(), bars.bid[0][exit]);
        assert_eq!(row[5], "MAX_BARS");
        assert_eq!(row[6], 5);
        assert!(close(
            row[7].as_f64().unwrap(),
            bars.bid[0][exit] / bars.ask[0][entry] - 1.0
        ));
    }
    let shorts: Vec<&Value> = rows.iter().filter(|r| r[1] == "short").collect();
    assert_eq!(shorts.len(), 2);
    let mid = |i: usize| (bars.bid[3][i] + bars.ask[3][i]) / 2.0;
    for (row, decided) in shorts.iter().zip([36usize, 132]) {
        let entry = decided + 1;
        // The first bar from the entry whose close is under the mean of the last four, or
        // the eighth bar held; bought back at the open after it.
        let signal = (entry..)
            .find(|&j| {
                mid(j) < (mid(j) + mid(j - 1) + mid(j - 2) + mid(j - 3)) / 4.0 || j - entry + 1 >= 8
            })
            .unwrap();
        assert_eq!(row[2].as_f64().unwrap(), bars.bid[0][entry]);
        assert_eq!(row[4].as_f64().unwrap(), bars.ask[0][signal + 1]);
        assert!(close(
            row[7].as_f64().unwrap(),
            1.0 - bars.ask[0][signal + 1] / bars.bid[0][entry]
        ));
        assert!(row[5] == "EXIT" || row[5] == "MAX_BARS");
    }
    // The numbers by side add up to the whole.
    let summary = &result["summary"];
    assert_eq!(summary["all"]["trades"], 4);
    assert_eq!(summary["long"]["trades"], 2);
    assert_eq!(summary["short"]["trades"], 2);
    let total: f64 = rows.iter().map(|r| r[7].as_f64().unwrap()).sum();
    assert!(close(summary["all"]["sum_return"].as_f64().unwrap(), total));
    assert!(close(
        summary["long"]["sum_return"].as_f64().unwrap()
            + summary["short"]["sum_return"].as_f64().unwrap(),
        total
    ));
    // The trades of 02-29 and of 03-01, by the month they were closed in.
    let monthly = result["monthly"]["rows"].as_array().unwrap();
    assert_eq!(monthly.len(), 2);
    assert_eq!(
        (&monthly[0][0], &monthly[0][1]),
        (&json!("2024-02"), &json!(2))
    );
    assert_eq!(
        (&monthly[1][0], &monthly[1][1]),
        (&json!("2024-03"), &json!(2))
    );
    assert_eq!(result["open_position"], Value::Null);
    assert_eq!(result["conflicts"], 0);

    // A shorter period decides fewer entries, and the same trade is the same trade.
    let later = run(
        &view,
        &compile(&base(&|q| q["from"] = json!("2024-03-01T06:00"))).unwrap(),
    )
    .unwrap();
    assert_eq!(later["rows"].as_array().unwrap().len(), 1);
    assert_eq!(later["rows"][0], *longs[1]);
    assert_eq!(later["summary"]["short"], Value::Null);
}

#[test]
fn a_stop_and_a_take_profit_close_inside_a_bar_and_slippage_moves_the_market_fills() {
    let (_root, view) = world();
    let bars = m15(&view);
    let query = |slippage: f64| {
        base(&|q| {
            q["long"] = json!({"entry": "m.minute_of_day == 540", "stop_loss": 0.0002, "take_profit": "0.0001 + 0 * m.close / m.close"});
            q["slippage_bps"] = json!(slippage);
        })
    };
    let result = run(&view, &compile(&query(0.0)).unwrap()).unwrap();
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for (row, decided) in rows.iter().zip([12usize, 108]) {
        let entry = decided + 1;
        let bought = bars.ask[0][entry];
        let (stop, take) = (bought * (1.0 - 0.0002), bought * (1.0 + 0.0001));
        // Followed bar by bar on the BID: the open beyond a level, then the stop, then the take.
        let (at, price, reason) = (entry..bars.len())
            .find_map(|j| {
                let [open, high, low] = [bars.bid[0][j], bars.bid[1][j], bars.bid[2][j]];
                if open <= stop {
                    Some((j, open, "STOP"))
                } else if open >= take {
                    Some((j, open, "TAKE"))
                } else if low <= stop {
                    Some((j, stop, "STOP"))
                } else if high >= take {
                    Some((j, take, "TAKE"))
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(row[5], reason);
        assert_eq!(row[4].as_f64().unwrap(), price);
        assert_eq!(row[6], at - entry + 1);
    }
    let reasons = &result["summary"]["all"]["reasons"];
    assert_eq!(
        reasons["STOP"].as_u64().unwrap() + reasons["TAKE"].as_u64().unwrap(),
        2
    );
    // Two basis points against every market fill: the buy is dearer.
    let slipped = run(&view, &compile(&query(2.0)).unwrap()).unwrap();
    assert!(close(
        slipped["rows"][0][2].as_f64().unwrap(),
        rows[0][2].as_f64().unwrap() * 1.0002
    ));
}

#[test]
fn a_query_is_checked_and_written_out_with_its_defaults() {
    let query = compile(&base(&|q| {
        q["let"] = json!({"ma": "rolling_mean(m.close, 20)"});
        q["short"] = json!({"entry": " m.close < ma ", "stop_loss": 0.002, "take_profit": "2 * m.spread / m.close"});
        q["slippage_bps"] = json!(0.5);
    }))
    .unwrap();
    assert_eq!(
        query.canonical,
        json!({
            "kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
            "from": "2024-02-29T06:00+09:00", "to": "2024-03-02T06:00+09:00",
            "day_start": "06:00",
            "let": {"ma": "rolling_mean(m.close, 20)"},
            "long": {"entry": "m.minute_of_day == 540", "exit": null, "stop_loss": null, "take_profit": null, "max_bars": 4},
            "short": {"entry": "m.close < ma", "exit": null, "stop_loss": 0.002, "take_profit": "2 * m.spread / m.close", "max_bars": null},
            "slippage_bps": 0.5,
            "limit": 100, "order": "asc",
        })
    );
    let again = compile(&query.canonical).unwrap();
    assert_eq!((&again.id, &again.canonical), (&query.id, &query.canonical));
    assert!(qrp_qql::is_query_id(&query.id) && qrp_qql::fx::is_fx(&query.canonical));

    let refused = |change: &dyn Fn(&mut Value)| compile(&base(change)).err().map(|e| e.code);
    // The cost of a fill is not left to a default.
    assert_eq!(
        refused(&|q| {
            q.as_object_mut().unwrap().remove("slippage_bps");
        }),
        Some("QQL_INVALID_QUERY")
    );
    assert_eq!(
        refused(&|q| q["slippage_bps"] = json!(-1)),
        Some("QQL_INVALID_QUERY")
    );
    // A number written as text is told to be written as a number (an expression is one value
    // per bar; a constant is not a series).
    let text = compile(&base(&|q| {
        q["long"] = json!({"entry": "m.gotobi", "stop_loss": "0.005", "max_bars": 3});
    }))
    .err()
    .expect("a number as text is refused");
    assert_eq!(text.code, "QQL_INVALID_QUERY");
    assert!(
        text.message.contains("文字列でなく数で書きます")
            && text.message.contains("long.stop_loss"),
        "{}",
        text.message
    );
    // A side needs an entry and a way out.
    assert_eq!(
        refused(&|q| {
            q.as_object_mut().unwrap().remove("long");
        }),
        Some("QQL_INVALID_QUERY")
    );
    assert_eq!(
        refused(&|q| q["long"] = json!({"entry": "m.gotobi"})),
        Some("QQL_INVALID_QUERY")
    );
    assert_eq!(
        refused(&|q| q["long"] = json!({"exit": "m.gotobi", "max_bars": 3})),
        Some("QQL_INVALID_QUERY")
    );
    assert_eq!(
        refused(&|q| q["long"]["max_bars"] = json!(0)),
        Some("QQL_INVALID_QUERY")
    );
    assert_eq!(
        refused(&|q| q["long"]["stop_loss"] = json!(0)),
        Some("QQL_INVALID_QUERY")
    );
    assert_eq!(
        refused(&|q| q["long"]["trailing"] = json!(0.01)),
        Some("QQL_INVALID_QUERY")
    );
    // The conditions are of the bars, and read nothing after the bar.
    assert_eq!(
        refused(&|q| q["long"]["entry"] = json!("m.close")),
        Some("QQL_INVALID_EXPRESSION")
    );
    assert_eq!(
        refused(&|q| q["long"]["stop_loss"] = json!("m.gotobi")),
        Some("QQL_INVALID_EXPRESSION")
    );
    assert_eq!(
        refused(&|q| q["long"]["entry"] = json!("fwd_return(3) > 0")),
        Some("QQL_LOOKAHEAD")
    );
    assert_eq!(
        refused(&|q| q["let"] = json!({"x": "rank(m.close)"})),
        Some("DSL_FX_UNSUPPORTED")
    );
    assert_eq!(
        refused(&|q| q["measure"] = json!({"r": "fwd_return(3)"})),
        Some("QQL_INVALID_QUERY")
    );
}

#[test]
fn a_day_of_a_trial_has_its_bars_and_the_trades_held_in_it_carried_ones_included() {
    let (_root, view) = world();
    // Decided at the close of the 05:30 bar, filled at 05:45 (the last bar of the trading day
    // that starts on 02-29 at 06:00) and held four bars: sold at the open of 06:45, in the
    // next trading day.
    let query = base(&|q| {
        q["long"] = json!({"entry": "m.minute_of_day == 330", "max_bars": 4, "stop_loss": 0.5});
    });
    let trial = compile(&query).unwrap();
    let result = run(&view, &trial).unwrap();
    assert_eq!(result["total_rows"], 1, "{result}");
    assert_eq!(
        result["trade_days"]["columns"],
        json!([
            "day",
            "trades",
            "sum_pips",
            "sum_return",
            "stop",
            "take",
            "exit",
            "max_bars"
        ])
    );
    let days = result["trade_days"]["rows"].as_array().unwrap();
    assert_eq!(days.len(), 1);
    // The day is the one the trade was closed in.
    assert_eq!(days[0][0], "2024-03-01");
    assert_eq!(days[0][1], 1);
    assert_eq!(days[0][2], result["rows"][0][8]);
    assert_eq!(days[0][7], 1);

    let first = day(&view, &trial, "2024-02-29", None).unwrap();
    let second = day(&view, &trial, "2024-03-01", None).unwrap();
    assert_eq!(first["from"], "2024-02-29T06:00+09:00");
    assert_eq!(first["to"], "2024-03-01T06:00+09:00");
    assert_eq!(first["bars"]["rows"].as_array().unwrap().len(), 1440);
    assert_eq!(second["bars"]["rows"][0][0], "2024-03-01T06:00+09:00");
    // Held over the boundary: in both days, the same trade.
    assert_eq!(first["trades"].as_array().unwrap().len(), 1);
    assert_eq!(first["trades"], second["trades"]);
    let trade = &first["trades"][0];
    assert_eq!(trade["entry_time"], "2024-03-01T05:45+09:00");
    assert_eq!(trade["exit_time"], "2024-03-01T06:45+09:00");
    assert_eq!(trade["reason"], "MAX_BARS");
    assert_eq!(trade["pips"], result["rows"][0][8]);
    // The stop stands half the entry price below it; the side has no take-profit.
    let entry = trade["entry_price"].as_f64().unwrap();
    assert!(close(trade["stop_price"].as_f64().unwrap(), entry * 0.5));
    assert_eq!(trade["take_price"], Value::Null);
    // The trial's own frame, and a day before the data.
    let coarse = day(&view, &trial, "2024-02-29", Some("m15")).unwrap();
    assert_eq!(coarse["bars"]["rows"].as_array().unwrap().len(), 96);
    let none = day(&view, &trial, "2024-02-27", None).unwrap();
    assert_eq!(none["bars"]["rows"], json!([]));
    assert_eq!(none["trades"], json!([]));
    assert_eq!(
        day(&view, &trial, "2024-2-29", None).unwrap_err().code,
        "QQL_INVALID_QUERY"
    );
    assert_eq!(
        day(&view, &trial, "2024-02-29", Some("m7"))
            .unwrap_err()
            .code,
        "QQL_INVALID_QUERY"
    );
}

#[test]
fn a_day_of_a_trial_has_its_lets_as_lines_on_the_trials_own_bars() {
    let (_root, view) = world();
    let query = base(&|q| {
        q["let"] = json!({"c": "m.close", "avg": "rolling_mean(c, 2)", "up": "c > avg"});
        q["long"] = json!({"entry": "up", "max_bars": 4});
    });
    let trial = compile(&query).unwrap();
    // The lines are of the trial's frame whatever frame the bars are shown in.
    let shown = day(&view, &trial, "2024-02-29", None).unwrap();
    let own = day(&view, &trial, "2024-02-29", Some("m15")).unwrap();
    assert_eq!(shown["lines"], own["lines"]);
    let lines = own["lines"].as_array().unwrap();
    let names: Vec<&str> = lines.iter().map(|l| l["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["avg", "c", "up"]);
    let (avg, c, up) = (&lines[0], &lines[1], &lines[2]);
    assert_eq!(avg["text"], "rolling_mean(c, 2)");
    assert_eq!(avg["frame"], "m15");
    assert_eq!(avg["columns"], json!(["t", "value"]));
    assert_eq!(
        (avg["condition"].clone(), up["condition"].clone()),
        (json!(false), json!(true))
    );
    let bars = own["bars"]["rows"].as_array().unwrap();
    let rows = |line: &Value| line["rows"].as_array().unwrap().clone();
    let (avg, c, up) = (rows(avg), rows(c), rows(up));
    assert_eq!((avg.len(), c.len(), up.len()), (96, 96, 96));
    for i in 1..96 {
        // One row a bar of the trial, at the bar's own time.
        assert_eq!(c[i][0], bars[i][0]);
        let (now, before) = (c[i][1].as_f64().unwrap(), c[i - 1][1].as_f64().unwrap());
        let mean = avg[i][1].as_f64().unwrap();
        assert!(close(mean, (now + before) / 2.0), "{i}: {mean}");
        // A condition is 1 or 0.
        assert_eq!(up[i][1].as_f64().unwrap(), f64::from(u8::from(now > mean)));
    }
    // A value that is not known is null: the mean of two bars at the first bar of the data.
    assert_eq!(avg[0][1], Value::Null);
    assert!(c[0][1].is_number());
    // A day without bars has the names and no rows; a trial without `let` has no lines.
    let none = day(&view, &trial, "2024-02-27", None).unwrap();
    assert_eq!(none["lines"][0]["rows"], json!([]));
    let plain = compile(&base(&|q| {
        q["long"] = json!({"entry": "m.minute_of_day == 330", "max_bars": 4});
    }))
    .unwrap();
    assert_eq!(
        day(&view, &plain, "2024-02-29", None).unwrap()["lines"],
        json!([])
    );
}

const MS15: i64 = 15 * FX_MINUTE_MICROS;

#[test]
fn the_calls_of_a_trial_are_its_entries_and_exits_at_the_end_of_the_bar_judged() {
    let (_root, view) = world();
    let query = compile(&base(&|_| {})).unwrap();
    let result = run(&view, &query).unwrap();
    let found = calls(&view, &query).unwrap();
    let trades = result["rows"].as_array().unwrap().len();
    assert_eq!(trades, 2);
    assert_eq!(found.calls.len(), 2 * trades);
    let bars = m15(&view);
    // The first long: decided at the end of the 09:00 bar (12), filled at the open of 13,
    // left by `max_bars` 4 after the close of 16 at the open of 17.
    let (entry, exit) = (&found.calls[0], &found.calls[1]);
    assert!(entry.entry && entry.side == "long");
    assert_eq!(entry.decided, bars.open_times[12] + MS15);
    assert_eq!(entry.filled, Some(bars.open_times[13]));
    assert!(close(entry.price.unwrap(), bars.ask[0][13]));
    assert!(!exit.entry);
    assert_eq!(exit.reason, Some("MAX_BARS"));
    assert_eq!(exit.decided, bars.open_times[16] + MS15);
    assert_eq!(exit.filled, Some(bars.open_times[17]));
    assert_eq!(
        found.last_bar,
        Some((*bars.open_times.last().unwrap(), true))
    );
}

#[test]
fn an_entry_decided_on_the_last_bar_waits_for_the_next_one_once_that_bar_is_complete() {
    // The last 15-minute bar begins 05:45 in Japan (2024-03-02) and its minutes are all there.
    let (_root, view) = world();
    let query = compile(&base(&|q| {
        q["long"]["entry"] = json!("m.minute_of_day == 345");
        q["long"]["stop_loss"] = json!(0.002);
        q["long"]["take_profit"] = json!("m.close / m.close * 0.003");
    }))
    .unwrap();
    let found = calls(&view, &query).unwrap();
    let last = found.calls.last().unwrap();
    let bars = m15(&view);
    assert!(last.entry && last.filled.is_none() && last.price.is_none());
    assert_eq!(last.decided, bars.open_times[bars.len() - 1] + MS15);
    // What an order for it is made of: the side, and the levels the rules give at that bar
    // (the same distances the fill at the next open reads).
    let waiting = found.waiting.unwrap();
    assert_eq!((waiting.side, waiting.stop), ("long", Some(0.002)));
    assert!(close(waiting.take.unwrap(), 0.003));
    // An entry that has its bar is not waited for.
    let filled = calls(&view, &compile(&base(&|_| {})).unwrap()).unwrap();
    assert_eq!(filled.waiting, None);
    // Half an hour less: the last hour bar (05:00) is still being made and decides nothing.
    let (_root, view) = world_of(2 * 1440 - 30);
    let query = compile(&base(&|q| {
        q["frame"] = json!("h1");
        q["long"]["entry"] = json!("m.minute_of_day == 300");
    }))
    .unwrap();
    let found = calls(&view, &query).unwrap();
    assert!(found.calls.iter().all(|c| c.filled.is_some()));
    assert_eq!(found.last_bar.map(|(_, complete)| complete), Some(false));
}

/// The calls over a view and a tail of minutes after it are those over a view that holds the
/// tail's minutes too (the bars made from the live rates stand in for the ones not in yet).
#[test]
fn the_calls_with_a_tail_are_those_of_a_view_that_holds_its_minutes() {
    let whole = 2 * 1440 - 30;
    let (_a, all) = world_of(whole);
    for frame in ["m1", "m15", "h1"] {
        let query = compile(&base(&|q| {
            q["frame"] = json!(frame);
            q["let"] = json!({"ma": "rolling_mean(m.close, 4)"});
            q["long"] = json!({"entry": "m.close < ma", "max_bars": 3});
        }))
        .unwrap();
        let expected = calls(&all, &query).unwrap();
        assert!(expected.calls.len() > 4, "{frame}");
        for held in [whole - 1, whole - 50, 1440] {
            let (_b, part) = world_of(held);
            // The tail begins before the view's last minute: those minutes are the view's.
            let tail = minute_bars(held - 3..whole);
            assert_eq!(
                calls_with_tail(&part, &query, &tail).unwrap(),
                expected,
                "{frame}, {held} held"
            );
            if held == 1440 {
                assert_ne!(calls(&part, &query).unwrap(), expected, "{frame}");
            }
        }
    }
}

/// The calls work their expressions out for the bars from the period's first on only: over a
/// period that begins late among the bars, with functions that read every bar since the
/// first (`ema`) and the last few (`rolling_mean`), they are the fills of the trial, whose
/// expressions are worked out over every bar.
#[test]
fn the_calls_of_a_period_late_among_the_bars_are_the_fills_of_the_trial() {
    let (_root, view) = world();
    for frame in ["m1", "m15"] {
        let query = compile(&base(&|q| {
            q["frame"] = json!(frame);
            q["from"] = json!("2024-03-01T09:00");
            q["let"] = json!({"fast": "ema(m.close, 5, start=first)", "slow": "rolling_mean(m.close, 30)"});
            q["long"] = json!({
                "entry": "fast > slow", "exit": "fast < slow",
                "stop_loss": "6 * rolling_mean(m.spread, 9) / m.close",
            });
            q["short"] = json!({"entry": "fast < slow", "max_bars": 7});
            q["limit"] = json!(1000);
        }))
        .unwrap();
        let result = run(&view, &query).unwrap();
        let column = |name: &str| {
            let names = result["columns"].as_array().unwrap();
            names.iter().position(|c| c == name).unwrap()
        };
        let (entry, exit) = (column("entry_price"), column("exit_price"));
        let fills: Vec<f64> = result["rows"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|row| [row[entry].as_f64().unwrap(), row[exit].as_f64().unwrap()])
            .collect();
        assert!(fills.len() > 8, "{frame}: {}", fills.len());
        let found = calls(&view, &query).unwrap();
        let called: Vec<f64> = found.calls.iter().filter_map(|c| c.price).collect();
        // A position still held at the end has an entry and no exit yet.
        assert!(called.len() >= fills.len() && called.len() <= fills.len() + 1);
        for (called, filled) in called.iter().zip(&fills) {
            assert_eq!(called.to_bits(), filled.to_bits(), "{frame}");
        }
    }
}

/// What a record of calls becomes with `found`: a call not there is added, and one that
/// waited gets its fill (the Service's record, fx_watch.rs).
fn written(record: &mut Vec<Call>, found: &[Call]) {
    for call in found {
        let same =
            |r: &&mut Call| (r.entry, r.side, r.decided) == (call.entry, call.side, call.decided);
        match record.iter_mut().find(same) {
            Some(seen) if seen.filled.is_none() => *seen = call.clone(),
            Some(_) => {}
            None => record.push(call.clone()),
        }
    }
    record.sort_by_key(|c| (c.decided, c.entry));
}

/// Judged again at every new minute, each time on from the record's last call, the record
/// ends as the calls of one run over all the bars.
#[test]
fn the_calls_resumed_minute_by_minute_are_those_of_one_run() {
    const HOURS: &str = "16:30";
    let whole = 2 * 1440 - 30;
    let (_a, all) = world_of(whole);
    let (_b, part) = world_of(1440);
    let rules = [
        ("m1", json!({"entry": "m.close < ma", "max_bars": 3})),
        (
            "m1",
            json!({"entry": "m.close < ma", "exit": "m.close > ma"}),
        ),
        (
            "m1",
            json!({"entry": "m.close < ma",
                "stop_loss": 0.0002, "take_profit": 0.00005}),
        ),
        (
            "m15",
            json!({"entry": "m.close < ma", "exit": "m.close > ma", "max_bars": 5}),
        ),
        // With the hours of the day: entries inside them only, and what is held is closed
        // at the time of day (`hours` is the query's, not the side's).
        (
            "m1",
            json!({"entry": "m.close < ma", "max_bars": 600, "hours": HOURS}),
        ),
        (
            "m15",
            json!({"entry": "m.close < ma", "max_bars": 90, "hours": HOURS}),
        ),
    ];
    for (frame, mut long) in rules {
        let hours = long.as_object_mut().unwrap().remove("hours");
        let query = compile(&base(&|q| {
            if let Some(hours) = &hours {
                q["hours"] = json!({
                    "entry_jst": [["09:00", "11:30"], ["13:00", "19:00"], ["22:00", "03:00"]],
                    "flat_jst": hours,
                });
            }
            q["frame"] = json!(frame);
            q["let"] = json!({"ma": "rolling_mean(m.close, 4)"});
            q["long"] = long.clone();
            q["short"] = json!({"entry": "m.close > ma", "max_bars": 2});
        }))
        .unwrap();
        let expected = calls(&all, &query).unwrap();
        assert!(expected.calls.len() > 8, "{frame} {long}");
        if long.get("stop_loss").is_some() {
            let by = |code| expected.calls.iter().any(|c| c.reason == Some(code));
            assert!(by("STOP") && by("TAKE"));
        }
        if hours.is_some() {
            let by = |code| expected.calls.iter().any(|c| c.reason == Some(code));
            assert!(by("TIME"), "{frame}");
        }
        let mut record: Vec<Call> = Vec::new();
        for minutes in 1440..=whole {
            let tail = minute_bars(1437..minutes);
            let found = calls_resumed(&part, &query, &tail, resume_point(&record)).unwrap();
            written(&mut record, &found.calls);
        }
        assert_eq!(record, expected.calls, "{frame} {long}");
    }
}

/// A position closed whole at a bar's close also looks at the entry of the other side at that
/// bar, which fills at the same open (docs/spec/qql.md 2.11 rule 4b): the 09:00 bar (12 of the
/// day's 96 bars; 06:00 in Japan is bar 0) buys, the 10:00 bar (16) sells what is held and goes
/// short at the open of bar 17, and the 11:00 bar (20) buys the short back at the open of 21.
#[test]
fn a_position_closed_whole_is_turned_over_at_the_same_open() {
    let (_root, view) = world();
    let bars = m15(&view);
    let result = run(
        &view,
        &compile(&base(&|q| {
            q["long"] =
                json!({"entry": "m.minute_of_day == 540", "exit": "m.minute_of_day == 600"});
            q["short"] =
                json!({"entry": "m.minute_of_day == 600", "exit": "m.minute_of_day == 660"});
        }))
        .unwrap(),
    )
    .unwrap();
    let rows = result["rows"].as_array().unwrap();
    // Two days, a long and a short each, in the order the trades end.
    assert_eq!(rows.len(), 4);
    for (day, pair) in rows.chunks(2).enumerate() {
        let at = day * 96;
        let (long, short) = (&pair[0], &pair[1]);
        assert_eq!(
            (long[1].as_str(), short[1].as_str()),
            (Some("long"), Some("short"))
        );
        assert_eq!(
            (long[5].as_str(), short[5].as_str()),
            (Some("EXIT"), Some("EXIT"))
        );
        // Bought at the ASK of bar 13, sold at the BID of bar 17; the short sells at the BID of
        // the same bar 17 and buys back at the ASK of bar 21.
        assert_eq!(long[2].as_f64().unwrap(), bars.ask[0][at + 13]);
        assert_eq!(long[4].as_f64().unwrap(), bars.bid[0][at + 17]);
        assert_eq!(short[2].as_f64().unwrap(), bars.bid[0][at + 17]);
        assert_eq!(short[4].as_f64().unwrap(), bars.ask[0][at + 21]);
        // The close and the entry are one time.
        assert_eq!(long[3], short[0]);
    }
    assert_eq!(result["conflicts"], 0);
}

/// The entry of the side that was closed is not taken again at the bar that closes it, and the
/// two sides both lit there are a conflict (no entry).
#[test]
fn a_position_is_not_turned_over_into_its_own_side_or_into_a_conflict() {
    let (_root, view) = world();
    let sides = |long: Value, short: Value| {
        let result = run(
            &view,
            &compile(&base(&|q| {
                q["long"] = long.clone();
                q["short"] = short.clone();
            }))
            .unwrap(),
        )
        .unwrap();
        let rows = result["rows"].as_array().unwrap().len();
        (rows, result["conflicts"].as_u64().unwrap())
    };
    // Its own side: closed at bar 16, whose entry is true again: not bought again.
    assert_eq!(
        sides(
            json!({"entry": "m.minute_of_day == 540 | m.minute_of_day == 600",
                "exit": "m.minute_of_day == 600"}),
            json!({"entry": "m.minute_of_day == 1", "max_bars": 4}),
        )
        .0,
        2
    );
    // Both sides lit at bar 16 (and only the long at 09:00): a conflict, nothing is entered.
    let (rows, conflicts) = sides(
        json!({"entry": "m.minute_of_day == 540 | m.minute_of_day == 600",
            "exit": "m.minute_of_day == 600"}),
        json!({"entry": "m.minute_of_day == 600", "max_bars": 4}),
    );
    assert_eq!((rows, conflicts), (2, 2));
}

/// The close and the entry of a turn at the last bar are two calls of one time, the close
/// first, and judged on from the close the next minute they have their fills.
#[test]
fn the_two_calls_of_a_turn_at_the_last_bar_are_given_their_fills_the_next_minute() {
    let query = compile(&base(&|q| {
        q["long"] = json!({"entry": "m.minute_of_day == 540", "exit": "m.minute_of_day == 600"});
        q["short"] = json!({"entry": "m.minute_of_day == 600", "exit": "m.minute_of_day == 660"});
    }))
    .unwrap();
    // The minutes up to 10:15 Japan time end bar 16.
    let (_a, to_bar_16) = world_of(255);
    let (_b, one_more) = world_of(256);
    let at_16 = calls(&to_bar_16, &query).unwrap();
    let [.., entry, exit, short] = &at_16.calls[..] else {
        panic!("{:?}", at_16.calls)
    };
    assert_eq!(
        (
            entry.entry,
            entry.side,
            exit.entry,
            exit.side,
            short.entry,
            short.side
        ),
        (true, "long", false, "long", true, "short")
    );
    assert_eq!(short.decided, exit.decided);
    assert_eq!(
        (exit.filled, short.filled, exit.reason),
        (None, None, Some("EXIT"))
    );
    // Judged again before bar 17 is there: nothing new, nothing lost.
    let again = calls_resumed(&to_bar_16, &query, &[], resume_point(&at_16.calls)).unwrap();
    let mut record = at_16.calls.clone();
    written(&mut record, &again.calls);
    assert_eq!(record, at_16.calls);
    // On from the close, with the minute that opens bar 17.
    let tail = minute_bars(255..256);
    let from = resume_point(&at_16.calls);
    assert_eq!(from, Some(exit));
    let found = calls_resumed(&to_bar_16, &query, &tail, from).unwrap();
    let mut record = at_16.calls.clone();
    written(&mut record, &found.calls);
    assert_eq!(record, calls(&one_more, &query).unwrap().calls);
    let [.., exit, short] = &record[..] else {
        panic!()
    };
    assert!(
        exit.filled.is_some() && exit.filled == short.filled,
        "{record:?}"
    );
}

/// A rule judged in the bar being made (`intrabar`, docs/spec/qql.md 2.11e): judged again at
/// every new minute on from the record's last call, the record ends as the calls of one run
/// over all the minutes (the bar of the frame made so far is what a minute reads, the entry
/// of a bar and the exit of a trade that ends in it decided once).
#[test]
fn the_calls_of_a_bar_in_the_making_resumed_minute_by_minute_are_those_of_one_run() {
    let whole = 2 * 1440 - 30;
    let (_a, all) = world_of(whole);
    let (_b, part) = world_of(1440);
    for (long, short) in [
        (
            json!({"entry": "m.close < ma", "exit": "m.close > ma", "max_bars": 3}),
            json!({"entry": "m.close > ma", "max_bars": 1}),
        ),
        (
            json!({"entry": "m.close < ma", "stop_loss": 0.0002, "take_profit": 0.00005, "max_bars": 2}),
            json!({"entry": "m.close > ma", "exit": "m.close < ma", "max_bars": 2}),
        ),
    ] {
        let query = compile(&base(&|q| {
            q["frame"] = json!("m15");
            q["intrabar"] = json!(true);
            q["let"] = json!({"ma": "rolling_mean(m.close, 4)"});
            q["long"] = long.clone();
            q["short"] = short.clone();
        }))
        .unwrap();
        let expected = calls(&all, &query).unwrap();
        assert!(expected.calls.len() > 8, "{long}");
        // Not the calls at the bars' ends: entries come in the bars' middles.
        assert!(
            expected
                .calls
                .iter()
                .filter(|c| c.entry)
                .any(|c| c.decided % (15 * 60_000_000) != 0),
            "{long}"
        );
        let mut record: Vec<Call> = Vec::new();
        for minutes in 1440..=whole {
            let tail = minute_bars(1437..minutes);
            let found = calls_resumed(&part, &query, &tail, resume_point(&record)).unwrap();
            written(&mut record, &found.calls);
        }
        assert_eq!(record, expected.calls, "{long}");
    }
    // What reads every bar since a start is refused for the calls (the cost of a minute).
    let reading = compile(&base(&|q| {
        q["frame"] = json!("m15");
        q["intrabar"] = json!(true);
        q["long"] = json!({"entry": "m.close < ema(m.close, 5, start=first)", "max_bars": 2});
    }))
    .unwrap();
    let error = calls(&all, &reading).err().unwrap();
    assert!(error.message.contains("intrabar"), "{}", error.message);
}

/// Lots and stages in the bar being made (`intrabar`, docs/spec/qql.md 2.11e): a lot is added
/// once in each bar of the frame however many minutes of it the condition holds; a stage of a
/// partial close fires once in a trade, at the minute its condition is first true, and
/// another stage can fire in the same bar later; none is given back when the bar ends with
/// both conditions false (a stage and a lot are decided, not tentative).
#[test]
fn lots_and_stages_in_the_bar_being_made_are_decided_once() {
    let (_root, view) = world();
    let run_with = |long: Value| {
        run(
            &view,
            &compile(&base(&|q| {
                q["frame"] = json!("m15");
                q["intrabar"] = json!(true);
                q["limit"] = json!(2000);
                q["long"] = long.clone();
            }))
            .unwrap(),
        )
        .unwrap()
    };
    // A lot is added at most once a bar: a trade held 3 bars of 15 minutes has at most the
    // entry and 3 lots added, though the condition holds at every minute.
    let added = run_with(json!({
        "entry": "m.close > 0", "max_bars": 100,
        "add": {"when": "m.close > 0", "qty": 1, "max_lots": 8},
        "max_bars_all": 3,
    }));
    let columns = added["columns"].as_array().unwrap();
    let lots = columns.iter().position(|c| c == "lots").unwrap();
    let most = added["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row[lots].as_u64().unwrap())
        .max()
        .unwrap();
    assert!((2..=4).contains(&most), "{most} lots");
    // Stages: the first holds at minutes 2 to 4 of a bar, the second at minute 5 only, neither
    // when the bar ends. Each fires once in the trade, the second in the same bar as the first.
    let staged = run_with(json!({
        "entry": "m.close > 0", "max_bars": 100,
        "scale_out": [
            {"when": "m.minutes >= 2 & m.minutes <= 4", "qty": 0.25},
            {"when": "m.minutes == 5", "qty": 0.25},
        ],
    }));
    let legs = &staged["legs"];
    let col = |name: &str| {
        legs["columns"]
            .as_array()
            .unwrap()
            .iter()
            .position(|c| c == name)
            .unwrap()
    };
    let (reason, exit) = (col("reason"), col("exit_time"));
    let rows: Vec<&Vec<Value>> = legs["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_array().unwrap())
        .filter(|r| r[0].as_u64() == Some(0) && r[reason] == "SCALE_OUT")
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    // The two are minutes apart, in the first bar the trade was held in.
    assert_ne!(rows[0][exit], rows[1][exit]);
}

/// A trade of lots told by its calls (docs/spec/qql.md 2.11d): an entry, the lots added, the
/// closes of a part and the one that ends it. Judged again at every new minute, on from the
/// first entry of the trade held (or the whole close of the last), the record ends as the
/// calls of one run over all the bars; and the calls tell what the trades say.
#[test]
fn the_calls_of_lots_resumed_minute_by_minute_are_those_of_one_run() {
    let whole = 2 * 1440 - 30;
    let (_a, all) = world_of(whole);
    let (_b, part) = world_of(1440);
    let query = compile(&base(&|q| {
        q["frame"] = json!("m1");
        q["let"] = json!({"ma": "rolling_mean(m.close, 4)"});
        q["long"] = json!({
            "entry": "m.close < ma",
            "max_bars": 12,
            "add": {"when": "m.close < lag(m.close, 1)", "qty": 1, "max_lots": 3},
            "scale_out": [{"when": "m.close > lag(m.close, 2)", "qty": 0.5}],
            "stop_loss_all": 0.0003,
        });
        q["short"] = json!({"entry": "m.close > ma", "max_bars": 2});
    }))
    .unwrap();
    let expected = calls(&all, &query).unwrap();
    let long = |c: &&Call| c.side == "long";
    let has = |entry: bool, partial: bool| {
        expected
            .calls
            .iter()
            .filter(long)
            .any(|c| c.entry == entry && c.qty.is_some() == partial)
    };
    // An entry, a lot added, a part closed and the close of what is left, all there.
    assert!(
        has(true, false) && has(true, true) && has(false, true) && has(false, false),
        "{:?}",
        expected.calls
    );
    let mut record: Vec<Call> = Vec::new();
    for minutes in 1440..=whole {
        let tail = minute_bars(1437..minutes);
        // On from the first entry of the trade held, or the close that ended the last.
        let whole: Vec<Call> = record.iter().filter(|c| c.qty.is_none()).cloned().collect();
        let found = calls_resumed(&part, &query, &tail, resume_point(&whole)).unwrap();
        written(&mut record, &found.calls);
    }
    assert_eq!(record, expected.calls);
    // The calls tell what the trades say: every series is one entry and the close that ends
    // it (but the one still held), with the lots added and the parts closed between them.
    let count = |entry: bool| {
        expected
            .calls
            .iter()
            .filter(|c| c.side == "long" && c.entry == entry && c.qty.is_none())
            .count()
    };
    let (entries, ends) = (count(true), count(false));
    assert!(
        ends > 3 && (entries == ends || entries == ends + 1),
        "{entries} {ends}"
    );
}

/// The period begins later than the record's last call (the signals were turned on again):
/// a position the record holds is still held, not entered a second time, and its exit comes
/// from the bars of the new period.
#[test]
fn a_run_resumed_in_a_later_period_keeps_the_position_of_the_record() {
    let (_root, view) = world();
    let at = |from: &str| {
        compile(&base(&|q| {
            q["frame"] = json!("m1");
            q["from"] = json!(from);
            // True at every bar: a run that begins flat enters at its first bar.
            q["long"] = json!({"entry": "m.close > 0", "max_bars": 600});
        }))
        .unwrap()
    };
    let first = calls(&view, &at("2024-02-29T10:00")).unwrap().calls;
    assert!(first[0].entry && first[0].filled.is_some());
    let later = at("2024-02-29T10:07");
    // Flat from the later period's first bar: the same position is entered again.
    let again = calls(&view, &later).unwrap().calls;
    assert!(again[0].entry);
    assert_ne!(again[0].decided, first[0].decided);
    // On from the record: no second entry, and the exit is that of the position held (600
    // bars from the bar it was filled at).
    let resumed = calls_resumed(&view, &later, &[], Some(&first[0]))
        .unwrap()
        .calls;
    assert!(!resumed[0].entry);
    assert_eq!(resumed[0].reason, Some("MAX_BARS"));
    assert_eq!(resumed[0].decided, first[1].decided);
    let mut record = vec![first[0].clone()];
    written(&mut record, &resumed);
    assert!(record.windows(2).all(|w| w[0].entry != w[1].entry));
    // A call that waited for its bar when the period moved gets its fill, under the same key.
    let waiting = Call {
        filled: None,
        price: None,
        ..first[0].clone()
    };
    let resumed = calls_resumed(&view, &later, &[], Some(&waiting))
        .unwrap()
        .calls;
    assert_eq!(resumed[0], first[0]);
}

#[test]
fn trade_stats_groups_every_trade_by_its_side_reason_and_hour() {
    let (_root, view) = world();
    let query = |change: &dyn Fn(&mut Value)| {
        base(&|q| {
            q["frame"] = json!("m1");
            let at = |from: u32| {
                (0..8)
                    .map(|k| format!("m.minute_of_day == {}", from + 120 * k))
                    .collect::<Vec<_>>()
                    .join(" | ")
            };
            q["long"] = json!({"entry": at(420), "stop_loss": 0.0002, "take_profit": 0.00005, "max_bars": 30});
            q["short"] = json!({"entry": at(480), "max_bars": 20});
            q["limit"] = json!(3);
            change(q);
        })
    };
    let plain = compile(&query(&|_| {})).unwrap();
    let asked = compile(&query(&|q| {
        q["trade_stats"] = json!({
            "group_by": ["side", "reason"],
            "agg": {"pips": "sum(pips)", "mean": "mean(return)", "won": "share(win)", "held": "mean(sessions)", "worst": "min(worst_pips)"},
        });
    }))
    .unwrap();
    // Asking for the table is another query, and does not change the trades.
    assert_ne!(plain.id, asked.id);
    assert_eq!(plain.canonical.get("trade_stats"), None);
    let (without, with) = (run(&view, &plain).unwrap(), run(&view, &asked).unwrap());
    assert_eq!(without.get("trade_stats"), None);
    assert_eq!(without["rows"], with["rows"]);
    assert_eq!(without["summary"], with["summary"]);

    // Every trade, read again without the limit, summed by hand.
    let all = run(
        &view,
        &compile(&query(&|q| q["limit"] = json!(5_000))).unwrap(),
    )
    .unwrap();
    let trades = all["rows"].as_array().unwrap();
    assert!(trades.len() > 3);
    let table = &with["trade_stats"];
    assert_eq!(table["group_by"], json!(["side", "reason"]));
    let groups = table["rows"].as_array().unwrap();
    assert!(groups.len() >= 3, "{groups:?}");
    let mut counted = 0;
    for group in groups {
        let members: Vec<&Value> = trades
            .iter()
            .filter(|t| t[1] == group["side"] && t[5] == group["reason"])
            .collect();
        assert!(!members.is_empty(), "{group}");
        counted += members.len();
        assert_eq!(group["trades"], members.len());
        let of = |at: usize| members.iter().map(move |t| t[at].as_f64().unwrap());
        let n = members.len() as f64;
        assert!(close(group["pips"].as_f64().unwrap(), of(8).sum()));
        assert!(close(
            group["mean"].as_f64().unwrap(),
            of(7).sum::<f64>() / n
        ));
        assert!(close(
            group["held"].as_f64().unwrap(),
            of(6).sum::<f64>() / n
        ));
        assert!(close(
            group["won"].as_f64().unwrap(),
            of(8).filter(|p| *p > 0.0).count() as f64 / n
        ));
        assert!(close(
            group["worst"].as_f64().unwrap(),
            of(11).fold(f64::INFINITY, f64::min)
        ));
    }
    assert_eq!(counted, trades.len());
    // The side is ordered long first, the reasons as the summary lists them.
    assert_eq!(groups[0]["side"], "long");
    assert_eq!(groups[groups.len() - 1]["side"], "short");

    // By the hour (Japan's) and the month the trade was entered in, of the pair.
    let hours = run(
        &view,
        &compile(&query(&|q| {
            q["trade_stats"] = json!({
                "group_by": ["instrument_id", "buy_month", "entry_hour"],
                "agg": {"pips": "sum(pips)"},
                "across": {"good": "positive(pips)", "bad": "negative(pips)"},
            });
        }))
        .unwrap(),
    )
    .unwrap();
    let by_hour = hours["trade_stats"]["rows"].as_array().unwrap();
    for group in by_hour {
        assert_eq!(group["instrument_id"], "USD_JPY");
        let (month, hour) = (
            group["buy_month"].as_str().unwrap(),
            group["entry_hour"].as_f64().unwrap(),
        );
        let members = trades.iter().filter(|t| {
            let entered = t[0].as_str().unwrap();
            entered.starts_with(month) && entered[11..13].parse::<f64>().unwrap() == hour
        });
        assert_eq!(group["trades"], members.count());
    }
    let across = &hours["trade_stats"]["across"];
    assert!(
        across["good"]["value"].as_u64().unwrap() + across["bad"]["value"].as_u64().unwrap()
            <= by_hour.len() as u64
    );

    // What the table cannot read is refused, with the columns it can.
    for wrong in [
        json!({"group_by": ["nothing"], "agg": {"n": "count"}}),
        json!({"group_by": ["side"], "agg": {"side": "count"}}),
        json!({"group_by": ["side"]}),
    ] {
        let refusal = compile(&query(&|q| q["trade_stats"] = wrong.clone()))
            .err()
            .unwrap();
        assert_eq!(refusal.code, "QQL_INVALID_QUERY", "{wrong}");
    }
}

#[test]
fn horizons_read_a_trade_again_a_fixed_number_of_bars_after_its_entry_and_its_exit() {
    let (_root, view) = world();
    let bars = m15(&view);
    let query = |change: &dyn Fn(&mut Value)| {
        base(&|q| {
            q["short"] = json!({"entry": "m.minute_of_day == 780", "max_bars": 6});
            change(q);
        })
    };
    let plain = compile(&query(&|_| {})).unwrap();
    let asked = compile(&query(&|q| q["horizons"] = json!([1, 3, 200]))).unwrap();
    assert_ne!(plain.id, asked.id);
    assert_eq!(plain.canonical.get("horizons"), None);
    assert_eq!(asked.canonical["horizons"], json!([1, 3, 200]));
    let (without, with) = (run(&view, &plain).unwrap(), run(&view, &asked).unwrap());
    assert_eq!(without["summary"], with["summary"]);
    let names: Vec<&str> = with["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    // The horizons' columns come after the fifteen there always are and before the three of
    // the bar the entry was decided at.
    let plain = without["columns"].as_array().unwrap();
    assert_eq!(plain[..15], with["columns"].as_array().unwrap()[..15]);
    assert_eq!(plain[15..], with["columns"].as_array().unwrap()[27..]);
    assert_eq!(plain.len(), 18);
    assert_eq!(
        names[15..19],
        [
            "after_entry_1_pips",
            "after_entry_1_best_pips",
            "after_entry_1_worst_pips",
            "after_exit_1_pips"
        ]
    );
    assert_eq!(names.len(), 15 + 12 + 3);
    let rows = with["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    let time_of = |text: &str| {
        bars.open_times
            .iter()
            .position(|t| jst(*t) == text)
            .unwrap()
    };
    let (mut longs, mut shorts, mut unknown) = (0, 0, 0);
    for (row, before) in rows.iter().zip(without["rows"].as_array().unwrap()) {
        let (cells, before) = (row.as_array().unwrap(), before.as_array().unwrap());
        assert_eq!(cells[..15], before[..15]);
        assert_eq!(cells[27..], before[15..]);
        let long = row[1] == "long";
        if long {
            longs += 1
        } else {
            shorts += 1
        }
        let (entry, exit) = (
            time_of(row[0].as_str().unwrap()),
            time_of(row[3].as_str().unwrap()),
        );
        let (bought, pips) = (row[2].as_f64().unwrap(), row[8].as_f64().unwrap());
        // A long leaves at the BID, a short at the ASK.
        let quotes = if long { &bars.bid } else { &bars.ask };
        let gain = |price: f64| {
            if long {
                (price - bought) / 0.01
            } else {
                (bought - price) / 0.01
            }
        };
        for (k, n) in [1usize, 3, 200].into_iter().enumerate() {
            let cells = &row.as_array().unwrap()[15 + 4 * k..19 + 4 * k];
            let last = entry + n - 1;
            if last < bars.len() {
                assert!(close(cells[0].as_f64().unwrap(), gain(quotes[3][last])));
                let reached: Vec<f64> = (entry..=last)
                    .flat_map(|j| [quotes[0][j], quotes[1][j], quotes[2][j]])
                    .map(gain)
                    .collect();
                assert!(close(
                    cells[1].as_f64().unwrap(),
                    reached.iter().copied().fold(f64::NEG_INFINITY, f64::max)
                ));
                assert!(close(
                    cells[2].as_f64().unwrap(),
                    reached.iter().copied().fold(f64::INFINITY, f64::min)
                ));
            } else {
                assert_eq!(cells[..3], [Value::Null, Value::Null, Value::Null]);
                unknown += 1;
            }
            let kept = exit + n - 1;
            if kept < bars.len() {
                let added = cells[3].as_f64().unwrap();
                assert!((added - (gain(quotes[3][kept]) - pips)).abs() < 1e-9);
            } else {
                assert_eq!(cells[3], Value::Null);
            }
        }
    }
    // Both sides are read, and the series ends before 200 bars from the last entries.
    assert!(longs > 0 && shorts > 0 && unknown > 0);

    // A table reads the same columns, and the share of the best the exit took.
    let table = run(
        &view,
        &compile(&query(&|q| {
            q["horizons"] = json!([3]);
            q["trade_stats"] = json!({
                "group_by": ["side"],
                "agg": {"at3": "mean(after_entry_3_pips)", "kept3": "mean(after_exit_3_pips)", "taken": "mean(captured)"},
            });
        }))
        .unwrap(),
    )
    .unwrap();
    for group in table["trade_stats"]["rows"].as_array().unwrap() {
        let members: Vec<&Value> = table["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t[1] == group["side"])
            .collect();
        let mean = |values: Vec<f64>| values.iter().sum::<f64>() / values.len() as f64;
        assert!(close(
            group["at3"].as_f64().unwrap(),
            mean(members.iter().map(|t| t[15].as_f64().unwrap()).collect())
        ));
        let taken: Vec<f64> = members
            .iter()
            .filter(|t| t[9].as_f64().unwrap() > 0.0)
            .map(|t| t[8].as_f64().unwrap() / t[9].as_f64().unwrap())
            .collect();
        if taken.is_empty() {
            assert_eq!(group["taken"], Value::Null);
        } else {
            assert!((group["taken"].as_f64().unwrap() - mean(taken)).abs() < 1e-9);
        }
    }
    // The columns of a horizon are only there when it is asked for.
    for wrong in [
        json!([]),
        json!([3, 3]),
        json!([5, 3]),
        json!([0]),
        json!([1, 2, 3, 4, 5]),
        json!(3),
        json!([1.5]),
    ] {
        let refusal = compile(&query(&|q| q["horizons"] = wrong.clone()))
            .err()
            .unwrap();
        assert_eq!(refusal.code, "QQL_INVALID_QUERY", "{wrong}");
    }
    let unasked = compile(&query(&|q| {
        q["trade_stats"] = json!({"agg": {"x": "mean(after_entry_3_pips)"}});
    }));
    assert_eq!(unasked.err().unwrap().code, "QQL_INVALID_QUERY");
}

/// A bar's open time as the results write it (Japan's time).
fn jst(micros: i64) -> String {
    let minutes = (micros / FX_MINUTE_MICROS + 540).rem_euclid(1440);
    let day = (micros / FX_MINUTE_MICROS + 540).div_euclid(1440) as i32;
    format!(
        "{}T{:02}:{:02}+09:00",
        Date(day),
        minutes / 60,
        minutes % 60
    )
}

#[test]
fn trade_stats_columns_are_read_at_the_bar_the_entry_was_decided_at() {
    let (_root, view) = world();
    let bars = m15(&view);
    let at = |from: u32| {
        (0..6)
            .map(|k| format!("m.minute_of_day == {}", from + 180 * k))
            .collect::<Vec<_>>()
            .join(" | ")
    };
    let query = |change: &dyn Fn(&mut Value)| {
        base(&|q| {
            q["let"] = json!({"mean4": "rolling_mean(m.close, 4)"});
            q["long"] = json!({"entry": at(420), "max_bars": 3});
            q["short"] = json!({"entry": at(510), "max_bars": 2});
            change(q);
        })
    };
    let stats = |columns: Value| {
        json!({
            "columns": columns,
            "group_by": ["above"],
            "agg": {"pips": "sum(pips)", "level": "mean(level)", "share": "share(above)"},
        })
    };
    let columns = json!({"above": "m.close > mean4", "level": "m.close"});
    let plain = compile(&query(&|q| {
        q["trade_stats"] = json!({"group_by": ["side"], "agg": {"pips": "sum(pips)"}});
    }))
    .unwrap();
    let asked = compile(&query(&|q| q["trade_stats"] = stats(columns.clone()))).unwrap();
    assert_eq!(plain.canonical["trade_stats"].get("columns"), None);
    assert_eq!(asked.canonical["trade_stats"]["columns"], columns);
    // The same columns written with other spaces are the same query.
    let spaced = compile(&query(&|q| {
        q["trade_stats"] = stats(json!({"above": "  m.close > mean4 ", "level": "m.close"}));
    }))
    .unwrap();
    assert_eq!(asked.id, spaced.id);
    let (without, with) = (run(&view, &plain).unwrap(), run(&view, &asked).unwrap());
    assert_eq!(without["rows"], with["rows"]);
    assert_eq!(without["summary"], with["summary"]);

    let trades = with["rows"].as_array().unwrap();
    assert!(trades.len() >= 8);
    // By hand: the close (the middle of the BID and the ASK) of the bar before the entry's
    // against the mean of the four closes up to it.
    let mut by_hand: [(u64, f64, f64); 2] = [(0, 0.0, 0.0); 2];
    for t in trades {
        let entry = bars
            .open_times
            .iter()
            .position(|o| jst(*o) == t[0].as_str().unwrap())
            .unwrap();
        let decided = entry - 1;
        let mid = |j: usize| (bars.bid[3][j] + bars.ask[3][j]) / 2.0;
        let level = mid(decided);
        let mean = (decided - 3..=decided).map(mid).sum::<f64>() / 4.0;
        let cell = &mut by_hand[usize::from(level > mean)];
        cell.0 += 1;
        cell.1 += t[8].as_f64().unwrap();
        cell.2 += level;
    }
    let groups = with["trade_stats"]["rows"].as_array().unwrap();
    assert_eq!(groups.len(), 2, "{groups:?}");
    for group in groups {
        let above = group["above"].as_bool().unwrap();
        let (count, pips, level) = by_hand[usize::from(above)];
        assert_eq!(group["trades"], count);
        assert!((group["pips"].as_f64().unwrap() - pips).abs() < 1e-9);
        let (got, hand) = (group["level"].as_f64().unwrap(), level / count as f64);
        assert!((got - hand).abs() < 1e-9, "{got} {hand}");
        assert_eq!(group["share"], if above { 1.0 } else { 0.0 });
    }

    // A column cannot read a later bar, take a name that is taken, or be anything but an
    // expression of the bars.
    for (wrong, code) in [
        (json!({"x": "fwd_return(3)"}), "QQL_LOOKAHEAD"),
        (json!({"pips": "m.close"}), "QQL_INVALID_QUERY"),
        (json!({"return": "m.close"}), "QQL_INVALID_QUERY"),
        (json!({"x": 3}), "QQL_INVALID_QUERY"),
        (json!({"1x": "m.close"}), "QQL_INVALID_QUERY"),
        (json!(["m.close"]), "QQL_INVALID_QUERY"),
    ] {
        let refusal = compile(&query(&|q| {
            q["trade_stats"] = json!({"columns": wrong.clone(), "agg": {"n": "count"}});
        }))
        .err()
        .unwrap();
        assert_eq!(refusal.code, code, "{wrong}: {}", refusal.message);
    }
}

#[test]
fn expected_sets_the_trades_beside_entering_at_every_bar_of_the_same_side_and_hour() {
    let (_root, view) = world();
    let bars = m15(&view);
    let at = |minutes: &[u32]| {
        minutes
            .iter()
            .map(|m| format!("m.minute_of_day == {m}"))
            .collect::<Vec<_>>()
            .join(" | ")
    };
    let query = |change: &dyn Fn(&mut Value)| {
        base(&|q| {
            // Longs decided at 08:45 and 09:15 (entered in the hours 9 and 9), and at 13:45
            // (entered at 14:00); shorts at 20:00 (entered at 20:15).
            q["long"] = json!({"entry": at(&[525, 555, 825]), "stop_loss": 0.0004, "max_bars": 5});
            q["short"] = json!({"entry": at(&[1200]), "take_profit": 0.0003, "max_bars": 7});
            q["slippage_bps"] = json!(0.5);
            change(q);
        })
    };
    let plain = compile(&query(&|_| {})).unwrap();
    let asked = compile(&query(&|q| q["expected"] = json!(true))).unwrap();
    assert_ne!(plain.id, asked.id);
    assert_eq!(plain.canonical.get("expected"), None);
    assert_eq!(asked.canonical["expected"], true);
    // `false` is the query without it.
    assert_eq!(
        compile(&query(&|q| q["expected"] = json!(false)))
            .unwrap()
            .id,
        plain.id
    );
    assert_eq!(
        compile(&query(&|q| q["expected"] = json!("yes")))
            .err()
            .unwrap()
            .code,
        "QQL_INVALID_QUERY"
    );
    let (without, with) = (run(&view, &plain).unwrap(), run(&view, &asked).unwrap());
    assert_eq!(without.get("expected"), None);
    assert_eq!(without["rows"], with["rows"]);
    assert_eq!(without["summary"], with["summary"]);

    // By hand: one trial per candidate bar, each entering at that bar alone.
    let from = bars
        .open_times
        .iter()
        .position(|t| jst(*t) == "2024-02-29T06:00+09:00")
        .unwrap();
    let minute =
        |bar: usize| ((bars.open_times[bar] / FX_MINUTE_MICROS + 540).rem_euclid(1440)) as u32;
    let trades = with["rows"].as_array().unwrap();
    let mut pips = std::collections::BTreeMap::<(String, u32), (Vec<f64>, Vec<f64>)>::new();
    for t in trades {
        let hour: u32 = t[0].as_str().unwrap()[11..13].parse().unwrap();
        pips.entry((t[1].as_str().unwrap().to_owned(), hour))
            .or_default()
            .0
            .push(t[8].as_f64().unwrap());
    }
    assert_eq!(pips.len(), 3, "{:?}", pips.keys());
    for decided in from..bars.len() - 1 {
        for side in ["long", "short"] {
            let hour = minute(decided + 1) / 60;
            let Some(cell) = pips.get_mut(&(side.to_owned(), hour)) else {
                continue;
            };
            let alone = run(
                &view,
                &compile(&query(&|q| {
                    let entry = format!(
                        "m.minute_of_day == {} & m.weekday == {}",
                        minute(decided),
                        weekday(bars.open_times[decided])
                    );
                    let other = if side == "long" { "short" } else { "long" };
                    q[side]["entry"] = json!(entry);
                    q[other] = Value::Null;
                }))
                .unwrap(),
            )
            .unwrap();
            let rows = alone["rows"].as_array().unwrap();
            // The world is two days of different weekdays: one bar matches, or none closes.
            assert!(rows.len() <= 1);
            if let Some(row) = rows.first() {
                cell.1.push(row[8].as_f64().unwrap());
            }
        }
    }
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let expected = &with["expected"];
    assert_eq!(expected["by"], json!(["side", "entry_hour"]));
    let hours = expected["hours"]["rows"].as_array().unwrap();
    assert_eq!(hours.len(), pips.len());
    let (mut weighted, mut own, mut count) = ([0.0, 0.0], [0.0, 0.0], [0.0, 0.0]);
    for row in hours {
        let key = (
            row[0].as_str().unwrap().to_owned(),
            row[1].as_u64().unwrap() as u32,
        );
        let (mine, others) = &pips[&key];
        assert_eq!(row[2], mine.len());
        assert_eq!(row[3], others.len());
        assert!(others.len() > mine.len());
        assert!((row[4].as_f64().unwrap() - mean(mine)).abs() < 1e-9);
        assert!(
            (row[5].as_f64().unwrap() - mean(others)).abs() < 1e-9,
            "{row}"
        );
        assert!((row[6].as_f64().unwrap() - (mean(mine) - mean(others))).abs() < 1e-9);
        let side = usize::from(key.0 == "short");
        weighted[side] += mine.len() as f64 * mean(others);
        own[side] += mine.iter().sum::<f64>();
        count[side] += mine.len() as f64;
    }
    for (side, name) in ["long", "short"].into_iter().enumerate() {
        let group = &expected[name];
        assert_eq!(group["trades"], count[side] as u64);
        assert!(
            (group["strategy"]["mean_pips"].as_f64().unwrap() - own[side] / count[side]).abs()
                < 1e-9
        );
        assert!(
            (group["expected"]["mean_pips"].as_f64().unwrap() - weighted[side] / count[side]).abs()
                < 1e-9
        );
    }
    let all = &expected["all"];
    assert_eq!(all["trades"], trades.len());
    assert!(
        (all["expected"]["mean_pips"].as_f64().unwrap()
            - (weighted[0] + weighted[1]) / (count[0] + count[1]))
            .abs()
            < 1e-9
    );
    assert!(
        (all["difference"]["mean_pips"].as_f64().unwrap()
            - (all["strategy"]["mean_pips"].as_f64().unwrap()
                - all["expected"]["mean_pips"].as_f64().unwrap()))
        .abs()
            < 1e-12
    );

    // A strategy that enters at every bar of its hour is its own expectation (hourly bars:
    // one candidate an hour, and the position is closed before the next day's).
    let every = run(
        &view,
        &compile(&query(&|q| {
            q["frame"] = json!("h1");
            q["long"] = json!({"entry": "m.hour == 9", "max_bars": 1});
            q["short"] = Value::Null;
            q["expected"] = json!(true);
        }))
        .unwrap(),
    )
    .unwrap();
    let group = &every["expected"]["all"];
    assert_eq!(group["trades"], 2);
    assert_eq!(group["candidates"], 2);
    assert!(
        group["difference"]["mean_pips"].as_f64().unwrap().abs() < 1e-9,
        "{group}"
    );
    assert_eq!(every["expected"]["short"], Value::Null);
}

/// 1 (Monday) ..= 7 (Sunday) of a bar's open time in Japan.
fn weekday(micros: i64) -> i64 {
    ((micros / FX_MINUTE_MICROS + 540).div_euclid(1440) + 3).rem_euclid(7) + 1
}

/// A rule may read a longer frame: the trade is decided on the frame's last bar that has
/// ended, the calls with a tail are those of a view that holds its minutes, and a `let`
/// that reads the frame is a line on the trial's own bars.
#[test]
fn a_rule_reads_a_longer_frame_at_its_last_bar_that_has_ended() {
    let (_root, view) = world();
    let bars = m15(&view);
    let mid = |i: usize| (bars.bid[3][i] + bars.ask[3][i]) / 2.0;
    let hour = |h: usize| mid(4 * h + 3);
    let query = base(&|q| {
        q["let"] = json!({"up": "h1.close > lag(h1.close, 1)"});
        q["long"] = json!({"entry": "up & m.minute_of_day >= 540", "max_bars": 1});
        q["to"] = json!("2024-03-01T06:00");
    });
    let trial = compile(&query).unwrap();
    let result = run(&view, &trial).unwrap();
    // The first bar from 09:00 (bar 12) where the last ended hour closed above the one
    // before it: bought at the next bar's open.
    let decided = (12usize..96)
        .find(|&i| {
            let ended = (i + 1) / 4;
            hour(ended - 1) > hour(ended - 2)
        })
        .unwrap();
    let first = &result["rows"].as_array().unwrap()[0];
    assert_eq!(first[2].as_f64().unwrap(), bars.ask[0][decided + 1]);

    // The line of `up`: the hour's answer on each bar of 15 minutes.
    let shown = day(&view, &trial, "2024-02-29", None).unwrap();
    let up = shown["lines"][0]["rows"].as_array().unwrap();
    assert_eq!(up.len(), 96);
    for (i, row) in up.iter().enumerate() {
        match (i + 1) / 4 {
            ended @ 2.. => assert_eq!(
                row[1].as_f64().unwrap(),
                f64::from(u8::from(hour(ended - 1) > hour(ended - 2))),
                "{i}"
            ),
            _ => assert_eq!(row[1], Value::Null, "{i}"),
        }
    }

    // With a tail: the hour and the four hours still being made are not read, so the calls
    // are those of a view that holds the tail's minutes.
    let whole = 2 * 1440 - 30;
    let (_a, all) = world_of(whole);
    for frame in ["m1", "m15", "h1"] {
        let query = compile(&base(&|q| {
            q["frame"] = json!(frame);
            q["let"] = json!({"ma": "rolling_mean(h4.close, 2)"});
            q["long"] = json!({"entry": "m.close < ma & h4.close < d1.high", "max_bars": 3});
        }))
        .unwrap();
        let expected = calls(&all, &query).unwrap();
        assert!(expected.calls.len() > 4, "{frame}");
        for held in [whole - 1, whole - 50, 1440] {
            let (_b, part) = world_of(held);
            let tail = minute_bars(held - 3..whole);
            assert_eq!(
                calls_with_tail(&part, &query, &tail).unwrap(),
                expected,
                "{frame}, {held} held"
            );
        }
    }

    // A frame not longer than the trial's own is refused.
    let error = compile(&base(&|q| {
        q["long"] = json!({"entry": "m15.close > 0", "max_bars": 1});
    }))
    .err()
    .unwrap();
    assert_eq!(error.code, "QQL_INVALID_QUERY");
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

/// A longer frame as Pine reads it with `close[1]` and `lookahead_on` (the frame bar before the
/// one the chart bar is in, on every bar of it) against what a rule reads here (the last frame
/// bar that has ended at the chart bar's end): the two differ on the last chart bar of each
/// frame bar, where the frame bar has just ended. `if(h1.is_new, lag(h1.close, 1), h1.close)`
/// is the Pine value (known-limits R58).
#[test]
fn a_longer_frame_read_as_pine_reads_the_bar_before_differs_on_the_last_bar_of_each_frame_bar() {
    let (_root, view) = world();
    let bars = m15(&view);
    let mid = |i: usize| mean_of(&[bars.bid[3][i], bars.ask[3][i]]);
    let hour = |h: usize| mid(4 * h + 3);
    let query = base(&|q| {
        q["let"] = json!({
            "here": "h1.close",
            "pine": "if(h1.is_new, lag(h1.close, 1), h1.close)",
        });
        q["long"] = json!({"entry": "m.minute_of_day == 540", "max_bars": 1});
        q["to"] = json!("2024-03-01T06:00");
    });
    let trial = compile(&query).unwrap();
    let shown = day(&view, &trial, "2024-02-29", None).unwrap();
    let lines = shown["lines"].as_array().unwrap();
    let value = |name: &str, i: usize| {
        let line = lines.iter().find(|l| l["name"] == name).expect(name);
        line["rows"].as_array().unwrap()[i][1].as_f64()
    };
    let mut differing = 0;
    for i in 8..96usize {
        // Here: the hour that ended at this bar's end, or the one before it.
        let ended = (i + 1) / 4 - 1;
        assert_eq!(value("here", i), Some(hour(ended)), "{i}");
        // Pine: always the hour before the one the bar is in.
        let pine = hour(i / 4 - 1);
        assert_eq!(value("pine", i), Some(pine), "{i}");
        if (i + 1) % 4 == 0 {
            differing += 1;
            assert_ne!(value("here", i), value("pine", i), "{i}");
        } else {
            assert_eq!(value("here", i), value("pine", i), "{i}");
        }
    }
    assert!(differing >= 20, "{differing}");
}

/// The bar a longer frame is making can be read already, by a primary bar of the finer frame:
/// `max_since(lag(h1.is_new, 1), m.high, start=first)` is the highest high of the hour so far, the bars from
/// the one after the hour ended on to this one (known-limits R60). The hour is as the finished
/// bar of the hour will be at its last primary bar, and no bar after the one read is looked at.
#[test]
fn the_bar_a_longer_frame_is_making_is_read_by_the_finer_frames_bars_since_its_start() {
    let (_root, view) = world();
    let bars = m15(&view);
    let mid = |v: usize, i: usize| mean_of(&[bars.bid[v][i], bars.ask[v][i]]);
    let query = base(&|q| {
        q["let"] = json!({
            "making_high": "max_since(lag(h1.is_new, 1), m.high, start=first)",
            "making_low": "min_since(lag(h1.is_new, 1), m.low, start=first)",
            "ended_high": "h1.high",
        });
        q["long"] = json!({"entry": "m.minute_of_day == 540", "max_bars": 1});
        q["to"] = json!("2024-03-01T06:00");
    });
    let trial = compile(&query).unwrap();
    let shown = day(&view, &trial, "2024-02-29", None).unwrap();
    let lines = shown["lines"].as_array().unwrap();
    let value = |name: &str, i: usize| {
        let line = lines.iter().find(|l| l["name"] == name).expect(name);
        line["rows"].as_array().unwrap()[i][1].as_f64()
    };
    for i in 8..96usize {
        // The primary bars from the start of this hour (four to the hour) to this one.
        let from = i / 4 * 4;
        let high = (from..=i).map(|k| mid(1, k)).fold(f64::MIN, f64::max);
        let low = (from..=i).map(|k| mid(2, k)).fold(f64::MAX, f64::min);
        // The bars here are made with float arithmetic (an open of 150.48399999999998), so a
        // bound of the middle high or low that is mathematically the plain middle may win by a
        // unit in the last place: within 4 of them, not the bits.
        let near = |got: Option<f64>, want: f64| {
            got.is_some_and(|got| (got - want).abs() <= 4.0 * f64::EPSILON * want.abs())
        };
        assert!(near(value("making_high", i), high), "{i}");
        assert!(near(value("making_low", i), low), "{i}");
        // At the last bar of the hour the making bar is the finished one, which the frame
        // reads from the same bar on.
        if (i + 1) % 4 == 0 {
            assert!(near(value("ended_high", i), high), "{i}");
        }
    }
}

/// `take_profit_close` and `stop_loss_close` are looked at by the close of each bar held and
/// leave at the next bar's open; a query without them is what it was.
#[test]
fn levels_looked_at_by_the_close_leave_at_the_next_open() {
    let (_root, view) = world();
    let bars = m15(&view);
    let plain = compile(&base(&|_| {})).unwrap();
    assert!(plain.canonical["long"].get("take_profit_close").is_none());
    let query = base(&|q| {
        q["long"] = json!({"entry": "m.minute_of_day == 540", "stop_loss": 0.01,
            "stop_loss_close": 0.0002, "take_profit_close": 0.0001});
    });
    let compiled = compile(&query).unwrap();
    assert_ne!(compiled.id, plain.id);
    assert_eq!(
        (
            &compiled.canonical["long"]["stop_loss_close"],
            &compiled.canonical["long"]["take_profit_close"]
        ),
        (&json!(0.0002), &json!(0.0001))
    );
    assert_eq!(compile(&compiled.canonical).unwrap().id, compiled.id);
    let result = run(&view, &compiled).unwrap();
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for (row, decided) in rows.iter().zip([12usize, 108]) {
        let entry = decided + 1;
        let bought = bars.ask[0][entry];
        let (stop, take) = (bought * (1.0 - 0.0002), bought * (1.0 + 0.0001));
        // Followed bar by bar on the BID's close: the first close at or beyond a level, and
        // the open of the bar after it.
        let (at, reason) = (entry..bars.len())
            .find_map(|j| {
                let close = bars.bid[3][j];
                if close <= stop {
                    Some((j + 1, "STOP_CLOSE"))
                } else if close >= take {
                    Some((j + 1, "TAKE_CLOSE"))
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(row[5], reason);
        assert_eq!(row[4].as_f64().unwrap(), bars.bid[0][at]);
        assert_eq!(row[6], at - entry + 1);
    }
    // The summary and the days count them when a side has such a level, and only then.
    let reasons = &result["summary"]["all"]["reasons"];
    assert_eq!(
        reasons["STOP_CLOSE"].as_u64().unwrap() + reasons["TAKE_CLOSE"].as_u64().unwrap(),
        2
    );
    let columns = result["trade_days"]["columns"].as_array().unwrap();
    assert_eq!(
        columns[columns.len() - 2..],
        [json!("stop_close"), json!("take_close")]
    );
    let without = run(&view, &plain).unwrap();
    assert!(
        without["summary"]["all"]["reasons"]
            .get("STOP_CLOSE")
            .is_none()
    );
    assert_eq!(
        without["trade_days"]["columns"].as_array().unwrap().len(),
        8
    );
    // A stop by the close needs the stop a venue would hold; a take-profit by the close is a
    // way out of its own.
    let alone = base(&|q| {
        q["long"] =
            json!({"entry": "m.minute_of_day == 540", "stop_loss_close": 0.0002, "max_bars": 4});
    });
    assert_eq!(compile(&alone).err().unwrap().code, "QQL_INVALID_QUERY");
    let take_only = base(&|q| {
        q["long"] = json!({"entry": "m.minute_of_day == 540", "take_profit_close": 0.0001});
    });
    assert!(compile(&take_only).is_ok());
}

/// A bar whose range reached the stop and the take-profit both fills at the one the minutes
/// inside it reached first; a minute that reached both, by its body; `stop_first` takes the
/// stop whatever the order was.
#[test]
fn the_minutes_inside_a_bar_tell_which_level_was_reached_first() {
    // USD/JPY flat at 100 (ASK 100.004), but for the minutes given (BID open, high, low,
    // close). 09:00 is bar 12: a long is filled at the open of bar 13 (minute 195).
    let world = |shaped: &[(i64, [f64; 4])]| {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let bars: Vec<FxBar> = minute_bars(0..1440)
            .into_iter()
            .enumerate()
            .map(|(m, bar)| {
                let bid = shaped
                    .iter()
                    .find(|(at, _)| *at == m as i64)
                    .map_or([100.0; 4], |(_, bid)| *bid);
                FxBar {
                    open_time: bar.open_time,
                    bid,
                    ask: bid.map(|p| p + 0.004),
                }
            })
            .collect();
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars("USD_JPY", &bars).unwrap();
        ingest.publish().unwrap();
        (root, plane.open_view().unwrap())
    };
    let query = |stop_first: bool| {
        base(&|q| {
            q["long"] = json!({
                "entry": "m.minute_of_day == 540", "max_bars": 4,
                "stop_loss": 0.005, "take_profit": 0.005,
            });
            q["to"] = json!("2024-03-01T06:00");
            if stop_first {
                q["stop_first"] = json!(true);
            }
        })
    };
    let ask = |view: &View, stop_first: bool| {
        let result = run(view, &compile(&query(stop_first)).unwrap()).unwrap();
        let rows = result["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        (
            rows[0][5].as_str().unwrap().to_owned(),
            result["summary"]["all"]["stop_and_take_in_one_bar"].clone(),
            result["summary"]["all"]["in_bar_order"].clone(),
        )
    };
    let (high, low) = ([100.0, 100.6, 100.0, 100.0], [100.0, 100.0, 99.4, 100.0]);
    // The high in minute 197, the low in minute 205: the take-profit was first.
    let (_root, view) = world(&[(197, high), (205, low)]);
    assert_eq!(
        ask(&view, false),
        (
            "TAKE".to_owned(),
            json!(1),
            json!({"minutes": 1, "hl_time": 0, "body": 0, "stop_first": 0})
        )
    );
    assert_eq!(
        ask(&view, true),
        (
            "STOP".to_owned(),
            json!(1),
            json!({"minutes": 0, "hl_time": 0, "body": 0, "stop_first": 1})
        )
    );
    // The calls are the trial's.
    let found = calls(&view, &compile(&query(false)).unwrap()).unwrap();
    assert_eq!(found.calls.last().unwrap().reason, Some("TAKE"));
    // The other way round: the stop.
    let (_root, view) = world(&[(197, low), (205, high)]);
    assert_eq!(ask(&view, false).0, "STOP");
    assert_eq!(ask(&view, false).2["minutes"], 1);
    // Both in minute 197. It closed below its open: the high came first (the take-profit).
    let (_root, view) = world(&[
        (197, [100.0, 100.6, 99.4, 99.9]),
        (198, [99.9, 100.0, 99.9, 100.0]),
    ]);
    assert_eq!(
        ask(&view, false),
        (
            "TAKE".to_owned(),
            json!(1),
            json!({"minutes": 0, "hl_time": 0, "body": 1, "stop_first": 0})
        )
    );
    // It closed above its open: the low came first (the stop).
    let (_root, view) = world(&[
        (197, [100.0, 100.6, 99.4, 100.1]),
        (198, [100.1, 100.1, 100.0, 100.0]),
    ]);
    assert_eq!(ask(&view, false).0, "STOP");
    assert_eq!(ask(&view, false).2["body"], 1);
    // The times its high and low were made at, when they are kept and sure, tell before the
    // body: the high was first (the take-profit), though the minute closed above its open.
    let first = minute_bars(0..1)[0].open_time;
    let kept = |at: i64, ms: [u32; 4], sure: [bool; 4]| {
        move |open_time: i64| {
            (open_time == first + at * FX_MINUTE_MICROS).then_some(HighLowTimes { ms, sure })
        }
    };
    let with = |view: &View, times: &(dyn Fn(i64) -> Option<HighLowTimes> + Sync)| {
        let trial = compile(&query(false)).unwrap();
        let result = run_with_times(view, &trial, Some(times)).unwrap();
        // The day's trades are those of the run.
        let day = day_with_times(view, &trial, "2024-02-29", None, Some(times)).unwrap();
        assert_eq!(day["trades"][0]["reason"], result["rows"][0][5]);
        (
            result["rows"][0][5].as_str().unwrap().to_owned(),
            result["summary"]["all"]["in_bar_order"].clone(),
        )
    };
    assert_eq!(
        with(&view, &kept(197, [1_000, 30_000, 1_000, 30_000], [true; 4])),
        (
            "TAKE".to_owned(),
            json!({"minutes": 0, "hl_time": 1, "body": 0, "stop_first": 0})
        )
    );
    // Times that are not sure (the BID's low was not the source's), or of another minute,
    // are not read: the body.
    for times in [
        kept(
            197,
            [1_000, 30_000, 1_000, 30_000],
            [true, false, true, true],
        ),
        kept(196, [1_000, 30_000, 1_000, 30_000], [true; 4]),
    ] {
        assert_eq!(with(&view, &times).0, "STOP");
        assert_eq!(with(&view, &times).1["body"], 1);
    }
    // It closed where it opened: nothing tells, and the stop is taken.
    let (_root, view) = world(&[(197, [100.0, 100.6, 99.4, 100.0])]);
    assert_eq!(
        ask(&view, false),
        (
            "STOP".to_owned(),
            json!(1),
            json!({"minutes": 0, "hl_time": 0, "body": 0, "stop_first": 1})
        )
    );
    // Only `stop_first: true` is written: a query without it is the query it was.
    let (plain, first) = (
        compile(&query(false)).unwrap(),
        compile(&query(true)).unwrap(),
    );
    assert!(plain.canonical.get("stop_first").is_none());
    assert_eq!(first.canonical["stop_first"], true);
    assert_ne!(plain.id, first.id);
}

/// A rule may read another pair by its name: the trade is decided on the pair's bar of the
/// same time. The calls (what the signals read) join the live bars of that pair too, as
/// those of the pair traded.
#[test]
fn a_rule_reads_another_pair_and_the_calls_join_its_live_bars_too() {
    // EUR/USD: the same times, a level that steps up at minute 600 (bar 40).
    let other = |minutes: std::ops::Range<i64>| -> Vec<FxBar> {
        minute_bars(minutes)
            .into_iter()
            .map(|bar| {
                let m = (bar.open_time - minute_bars(0..1)[0].open_time) / 60_000_000;
                let level = if m >= 600 { 1.25 } else { 1.125 };
                FxBar {
                    open_time: bar.open_time,
                    bid: [level; 4],
                    ask: [level + 0.0001; 4],
                }
            })
            .collect()
    };
    let world = |minutes: i64| {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_fx_bars("USD_JPY", &minute_bars(0..minutes))
            .unwrap();
        ingest.add_fx_bars("EUR_USD", &other(0..minutes)).unwrap();
        ingest.publish().unwrap();
        let view = plane.open_view().unwrap();
        (root, view)
    };
    let (_root, view) = world(2 * 1440);
    let bars = m15(&view);
    let query = base(&|q| {
        q["long"] = json!({"entry": "eurusd.close > lag(eurusd.close, 1)", "max_bars": 2});
        q["to"] = json!("2024-03-01T06:00");
    });
    let trial = compile(&query).unwrap();
    assert_eq!(trial.pairs_read(), ["EUR_USD"]);
    let result = run(&view, &trial).unwrap();
    let rows = result["rows"].as_array().unwrap();
    // Bar 40 is the first whose close is above the one before: bought at bar 41's open.
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0][2].as_f64(), Some(bars.ask[0][41]));
    let whole = calls(&view, &trial).unwrap();
    assert_eq!(whole.calls.len(), 2);
    assert_eq!(whole.calls[0].price, Some(bars.ask[0][41]));

    // A view that ends before the step, and the live bars of both pairs after it: the calls
    // of the view that holds them all.
    let (_part_root, part) = world(500);
    let live = |beside: Vec<FxBar>, until: Option<i64>| {
        let own = minute_bars(500..2 * 1440);
        let beside = [("EUR_USD", beside)];
        let tails = Tails {
            own: &own,
            beside: &beside,
            until,
        };
        calls_resumed_timed(&part, &trial, &tails, None).unwrap().0
    };
    assert_eq!(live(other(500..2 * 1440), None), whole);
    // Without the other pair's, it is read as the view holds it: no step, no call.
    assert_eq!(live(Vec::new(), None).calls, []);
    // The other pair known up to minute 613 only, and every pair read up to there: what a
    // view of 614 minutes says (bar 40 is not whole, so nothing is decided on it), whatever
    // the minutes held after it.
    let (_short_root, short) = world(614);
    let cut = minute_bars(614..615)[0].open_time;
    assert_eq!(
        live(other(500..614), Some(cut)),
        calls(&short, &trial).unwrap()
    );
    assert_eq!(
        live(other(500..2 * 1440), Some(cut)),
        calls(&short, &trial).unwrap()
    );
    let (_long_root, long) = world(2 * 1440);
    let tails = Tails {
        until: Some(cut),
        ..Tails::default()
    };
    assert_eq!(
        calls_resumed_timed(&long, &trial, &tails, None).unwrap().0,
        calls(&short, &trial).unwrap()
    );
}

/// A rule reads the policy rates of the pair's two currencies (`series/policy_rate.csv`
/// beside the Data Plane): a row is read from the day it is known (UTC), and without the
/// file the rates are unknown at every bar.
#[test]
fn a_rule_reads_the_policy_rates_from_the_day_each_row_is_known() {
    let query = base(&|q| {
        q["long"] = json!({"entry": "m.base_rate - m.quote_rate < 5.5", "max_bars": 4});
    });
    let trial = compile(&query).unwrap();
    let (root, view) = world();
    let mut rates = qrp_data::PolicyRates::default();
    rates
        .import(
            "date,currency,percent\n2024-01-01,USD,5.5\n2024-01-01,JPY,-0.1\n2024-02-29,USD,5.25\n",
            qrp_data::RatesKnown::NextDay,
        )
        .unwrap();
    rates.write(root.path()).unwrap();
    let bars = m15(&view);
    let result = run(&view, &trial).unwrap();
    // The cut dated 02-29 is known from 03-01 00:00 UTC, bar 108 (27 hours after the
    // first): the difference is 5.6 before it and 5.35 from it on. Bought at bar 109's open.
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows[0][2].as_f64(), Some(bars.ask[0][109]));
    assert_eq!(result["unknown_entries"], json!(0));
    let notes = result["notes"].to_string();
    assert!(
        notes.contains("JPY は 2024-01-01 まで、USD は 2024-02-29 まで"),
        "{notes}"
    );

    let (_bare_root, bare) = world();
    let result = run(&bare, &trial).unwrap();
    assert_eq!(result["rows"].as_array().unwrap().len(), 0);
    assert!(result["unknown_entries"].as_u64().unwrap() > 0);
    assert!(result["notes"].to_string().contains("USD は無し"));
    // A rule that reads no rate says nothing of them.
    let plain = run(&bare, &compile(&base(&|_| {})).unwrap()).unwrap();
    assert!(!plain["notes"].to_string().contains("policy_rate"));
}

/// A rule reads the CFTC's reports of the pair's two currencies (`series/cot.csv` beside
/// the Data Plane): the latest report known by the day (UTC) a bar begins on, the dollar's
/// being the dollar index's. Without a report known, and without the file, the fields are
/// unknown.
#[test]
fn a_rule_reads_the_latest_report_of_the_cftc_known_by_the_bars_day() {
    let query = |entry: &str| {
        compile(&base(&|q| {
            q["long"] = json!({"entry": entry, "max_bars": 4})
        }))
        .unwrap()
    };
    let trial = query("m.quote_cot_lev_long - m.quote_cot_lev_short > 0");
    let (root, view) = world();
    let mut cot = qrp_data::Cot::default();
    // The yen's futures: leveraged funds net short in the report of 02-20 (out on 02-26,
    // read from 02-27) and net long in the one of 02-23 (out on 02-29, read from 03-01).
    cot.import(
        "report_date_as_yyyy_mm_dd,cftc_contract_market_code,open_interest_all,lev_money_positions_long,lev_money_positions_short\n2024-02-20,097741,100,10,20\n2024-02-23,097741,100,30,20\n",
        qrp_data::CotKnown::History,
    )
    .unwrap();
    cot.write(root.path()).unwrap();
    // No record of the days the reports came out on: none is read.
    let (unread_root, unread_view) = world();
    cot.write(unread_root.path()).unwrap();
    let unread = run(&unread_view, &trial).unwrap();
    assert_eq!(unread["rows"].as_array().unwrap().len(), 0);
    assert!(
        unread["notes"]
            .to_string()
            .contains("いま読んでいない基準日は2個")
    );
    let mut released = qrp_data::CotReleased::default();
    released
        .add("date,released,source\n2024-02-20,2024-02-26,https://example.invalid/a\n2024-02-23,2024-02-29,https://example.invalid/b\n")
        .unwrap();
    released.write(root.path()).unwrap();
    let bars = m15(&view);
    let result = run(&view, &trial).unwrap();
    // 03-01 00:00 UTC is bar 108: net long from it on. Bought at bar 109's open.
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows[0][2].as_f64(), Some(bars.ask[0][109]));
    assert_eq!(result["unknown_entries"], json!(0));
    let notes = result["notes"].to_string();
    assert!(
        notes.contains("JPY は 2024-02-20〜2024-02-23、USD（DXY） は無し"),
        "{notes}"
    );
    // The days since the report's date: 9 and 10 with the first report, 7 from 03-01 on.
    let fresh = run(&view, &query("m.quote_cot_age == 7")).unwrap();
    assert_eq!(fresh["rows"][0][2].as_f64(), Some(bars.ask[0][109]));
    // The report before the latest one: none known before 03-01, the one of 02-20 from it on.
    let more = run(
        &view,
        &query("m.quote_cot_lev_long - m.quote_cot_prev_lev_long == 20"),
    )
    .unwrap();
    assert_eq!(more["rows"][0][2].as_f64(), Some(bars.ask[0][109]));
    assert!(more["unknown_entries"].as_u64().unwrap() > 0);
    // A column the reports do not tell, and a currency without a report, are unknown.
    for entry in [
        "m.quote_cot_noncomm_long > 0",
        "m.base_cot_open_interest > 0",
    ] {
        let result = run(&view, &query(entry)).unwrap();
        assert_eq!(result["rows"].as_array().unwrap().len(), 0, "{entry}");
        assert!(result["unknown_entries"].as_u64().unwrap() > 0, "{entry}");
    }

    let (_bare_root, bare) = world();
    let result = run(&bare, &trial).unwrap();
    assert_eq!(result["rows"].as_array().unwrap().len(), 0);
    assert!(result["unknown_entries"].as_u64().unwrap() > 0);
    assert!(result["notes"].to_string().contains("JPY は無し"));
    // A rule that reads no report says nothing of them.
    let plain = run(&bare, &compile(&base(&|_| {})).unwrap()).unwrap();
    assert!(!plain["notes"].to_string().contains("cot.csv"));
}

/// A rule reads the swap told for the bar's day in Japan (`series/fx_swap.csv` beside the
/// Data Plane) from the day (UTC) the row is known; a day without a row known by then is
/// unknown, and so is every bar without the file.
#[test]
fn a_rule_reads_the_swap_of_the_bars_day_in_japan_from_the_day_it_is_known() {
    let query = base(&|q| {
        q["long"] = json!({"entry": "m.swap_buy / m.swap_days > 100", "max_bars": 4});
    });
    let trial = compile(&query).unwrap();
    let (root, view) = world();
    let day = |text: &str| qrp_data::Date::parse(text).unwrap();
    let told = |date: &str, buy: f64, days: u32| qrp_data::SwapTold {
        pair: "USD_JPY",
        date: day(date),
        sell: -buy - 10.0,
        buy,
        days,
    };
    let mut swaps = qrp_data::FxSwaps::default();
    swaps.add(&[told("2024-02-29", 50.0, 1)], Some(day("2024-02-28")));
    swaps.add(&[told("2024-03-01", 450.0, 3)], Some(day("2024-03-01")));
    // Told for a day the bars do not reach: read by none of them.
    swaps.add(&[told("2024-03-04", 900.0, 1)], Some(day("2024-02-28")));
    swaps.write(root.path()).unwrap();
    let bars = m15(&view);
    let result = run(&view, &trial).unwrap();
    // The bars begin at 06:00 in Japan on 02-29 (21:00 UTC the day before). Bars 0..72
    // are 02-29 in Japan: 50 for 1 day. From bar 72 (15:00 UTC) the day in Japan is 03-01,
    // whose row is known from 03-01 UTC, bar 108: unknown until then, 450 for 3 days from
    // it on. Bought at bar 109's open. The last 24 bars (from 15:00 UTC on 03-01) are 03-02
    // in Japan, a day no row tells of: unknown, as the 36 before the row was known.
    let rows = result["rows"].as_array().unwrap();
    assert_eq!(rows[0][2].as_f64(), Some(bars.ask[0][109]));
    assert_eq!(result["unknown_entries"], json!(60));
    let notes = result["notes"].to_string();
    assert!(
        notes.contains("USD_JPY は 2024-02-29〜2024-03-04"),
        "{notes}"
    );

    let (_bare_root, bare) = world();
    let result = run(&bare, &trial).unwrap();
    assert_eq!(result["rows"].as_array().unwrap().len(), 0);
    assert!(result["unknown_entries"].as_u64().unwrap() > 0);
    assert!(result["notes"].to_string().contains("USD_JPY は無し"));
    // A rule that reads no swap says nothing of them.
    let plain = run(&bare, &compile(&base(&|_| {})).unwrap()).unwrap();
    assert!(!plain["notes"].to_string().contains("fx_swap"));
}

/// A side may move its stop while it holds (`stop_trail`, `stop_breakeven`, `stop_step`):
/// written only when there, counted in the summary, and not for the calls yet.
#[test]
fn a_moved_stop_is_written_counted_and_refused_by_the_calls() {
    let (_root, view) = world();
    let query = |change: &dyn Fn(&mut Value)| {
        base(&|q| {
            q["long"] =
                json!({"entry": "m.hour != lag(m.hour, 1)", "stop_loss": 0.002, "max_bars": 12});
            change(&mut q["long"]);
        })
    };
    let plain = compile(&query(&|_| {})).unwrap();
    let moving = compile(&query(&|long| {
        long["stop_trail"] = json!(0.0005);
        long["stop_breakeven"] = json!("2 * m.spread / m.close");
        long["stop_step"] = json!(0.0001);
    }))
    .unwrap();
    assert!(plain.canonical["long"].get("stop_trail").is_none());
    assert_eq!(moving.canonical["long"]["stop_trail"], 0.0005);
    assert_eq!(
        moving.canonical["long"]["stop_breakeven"],
        "2 * m.spread / m.close"
    );
    assert_eq!(moving.canonical["long"]["stop_step"], 0.0001);
    assert_eq!(compile(&moving.canonical).unwrap().id, moving.id);
    let (before, after) = (run(&view, &plain).unwrap(), run(&view, &moving).unwrap());
    assert!(before["summary"]["all"].get("stop_moves").is_none());
    let moves = &after["summary"]["all"]["stop_moves"];
    let (moved, stopped) = (
        moves["moved"].as_u64().unwrap(),
        moves["stopped_after_move"].as_u64().unwrap(),
    );
    // The level swings by half a yen: stops are moved, and some of them are reached.
    assert!(moved > 0 && stopped > 0 && stopped <= moved, "{moves}");
    // A stop moved only towards the price loses no more than the first stop would.
    let worst = |result: &Value| result["summary"]["all"]["worst"].as_f64().unwrap();
    assert!(worst(&after) >= worst(&before) - 1e-12);
    // What is moved is the stop that is there.
    for key in ["stop_trail", "stop_breakeven"] {
        let error = compile(&query(&|long| {
            long["stop_loss"] = Value::Null;
            long[key] = json!(0.001);
        }))
        .err()
        .unwrap();
        assert!(error.message.contains("stop_loss"), "{}", error.message);
    }
    assert!(compile(&query(&|long| long["stop_step"] = json!(0.001))).is_err());
    let error = calls(&view, &moving).err().unwrap();
    assert_eq!(error.code, "QQL_INVALID_QUERY");
    assert!(error.message.contains("売買の合図"), "{}", error.message);
}

/// A side may hold several lots (`add`, `scale_out`, `stop_loss_all`, `take_profit_all`,
/// `max_bars_all`): written only when there, a trade says what it was made of, and refused where
/// the lots held have no place yet (the calls, `expected`).
#[test]
fn lots_are_written_counted_and_refused_by_the_calls() {
    let (_root, view) = world();
    let query = |change: &dyn Fn(&mut Value)| {
        base(&|q| {
            q["long"] =
                json!({"entry": "m.hour != lag(m.hour, 1)", "stop_loss": 0.002, "max_bars": 12});
            change(&mut q["long"]);
        })
    };
    let plain = compile(&query(&|_| {})).unwrap();
    let lots = compile(&query(&|long| {
        long["add"] = json!({"when": "m.close > lag(m.close, 2)"});
        long["scale_out"] = json!([
            {"when": "m.close > lag(m.close, 4)", "qty": 0.5},
            {"when": "m.close < lag(m.close, 3)"},
        ]);
        long["stop_loss_all"] = json!(0.003);
        long["max_bars_all"] = json!(20);
    }))
    .unwrap();
    for key in ["add", "scale_out", "stop_loss_all", "max_bars_all"] {
        assert!(plain.canonical["long"].get(key).is_none(), "{key}");
    }
    // What was left out is written out: 1 of the first entry, at most 4 lots held; a half.
    assert_eq!(
        lots.canonical["long"]["add"],
        json!({"when": "m.close > lag(m.close, 2)", "qty": 1.0, "max_lots": 4})
    );
    assert_eq!(lots.canonical["long"]["scale_out"][1]["qty"], 0.5);
    assert_eq!(lots.canonical["long"]["stop_loss_all"], 0.003);
    assert_eq!(compile(&lots.canonical).unwrap().id, lots.id);
    assert_ne!(plain.id, lots.id);
    let (before, after) = (run(&view, &plain).unwrap(), run(&view, &lots).unwrap());
    let columns = |result: &Value| -> Vec<String> {
        result["columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap().to_owned())
            .collect()
    };
    assert!(!columns(&before).contains(&"legs".to_owned()));
    let columns = columns(&after);
    assert_eq!(columns[columns.len() - 3..], ["legs", "lots", "max_qty"]);
    // Every row says what it was made of: a lot or more, a leg for each lot at least, and at
    // most 4 held at once (`max_lots` left out).
    let mut several = 0;
    for row in after["rows"].as_array().unwrap() {
        let row = row.as_array().unwrap();
        let (legs, lots, most) = (
            row[row.len() - 3].as_u64().unwrap(),
            row[row.len() - 2].as_u64().unwrap(),
            row[row.len() - 1].as_f64().unwrap(),
        );
        assert!(
            lots >= 1 && legs >= lots && (1.0..=4.0).contains(&most),
            "{row:?}"
        );
        several += usize::from(legs > 1 || lots > 1);
    }
    assert!(several > 0, "no trade of several lots or legs: {after}");
    // The fills of every trade listed, a row each (docs/spec/qql.md 2.11d): a trade's rows
    // are as many as its `legs`, their quantities add up to what was entered (a lot and an
    // add are 1 each), and the trade's return is the money the fills won over what they put
    // in (the fills' returns weighted by quantity × entry price).
    assert!(before["legs"].is_null());
    let leg_rows = after["legs"]["rows"].as_array().unwrap();
    assert_eq!(after["legs"]["columns"][0], "trade");
    for (k, row) in after["rows"].as_array().unwrap().iter().enumerate() {
        let row = row.as_array().unwrap();
        let mine: Vec<&Vec<Value>> = leg_rows
            .iter()
            .map(|r| r.as_array().unwrap())
            .filter(|r| r[0].as_u64() == Some(k as u64))
            .collect();
        assert_eq!(
            mine.len() as u64,
            row[row.len() - 3].as_u64().unwrap(),
            "{row:?}"
        );
        let entered: f64 = mine.iter().map(|r| r[2].as_f64().unwrap()).sum();
        assert!(
            (entered - row[row.len() - 2].as_f64().unwrap()).abs() < 1e-9,
            "{row:?}"
        );
        let (gained, put_in) = mine.iter().fold((0.0, 0.0), |(g, p), r| {
            let weight = r[2].as_f64().unwrap() * r[4].as_f64().unwrap();
            (g + weight * r[8].as_f64().unwrap(), p + weight)
        });
        let ratio = row[7].as_f64().unwrap();
        assert!(
            (gained / put_in - ratio).abs() < 1e-9,
            "{k}: {} != {ratio}",
            gained / put_in
        );
    }
    assert!(after["notes"].to_string().contains("積み増し・部分決済"));
    // `expected` compares a single lot.
    let error = compile(&base(&|q| {
        q["expected"] = json!(true);
        q["long"] =
            json!({"entry": "m.hour == 3", "max_bars": 3, "scale_out": [{"when": "m.hour == 4"}]});
    }))
    .err()
    .unwrap();
    assert!(error.message.contains("expected"), "{}", error.message);
    for wrong in [
        json!({"add": {"when": "m.hour == 3", "qty": 0}}),
        json!({"add": {"when": "m.hour == 3", "max_lots": 9}}),
        json!({"add": {"qty": 1}}),
        json!({"add": {"when": "m.hour == 3", "size": 1}}),
        json!({"scale_out": []}),
        json!({"scale_out": [{"when": "m.hour == 3", "qty": 0.5, "of": "rest"}]}),
        json!({"scale_out": "m.hour == 3"}),
        json!({"max_bars_all": 0}),
        json!({"stop_loss_all": -1}),
    ] {
        let error = compile(&query(&|long| {
            for (key, value) in wrong.as_object().unwrap() {
                long[key] = value.clone();
            }
        }))
        .err()
        .unwrap();
        assert_eq!(error.code, "QQL_INVALID_QUERY", "{wrong}");
    }
    // The names of `vary` are read in the distance of the whole position.
    let varied = qrp_qql::fx_trial_vary::compile(&base(&|q| {
        q["kind"] = json!("fx_trial_vary");
        q["long"] = json!({
            "entry": "m.hour != lag(m.hour, 1)",
            "stop_loss": 0.002,
            "max_bars": 12,
            "add": {"when": "m.close > lag(m.close, 2)"},
            "stop_loss_all": "wide",
        });
        q["vary"] = json!([{"name": "wide", "values": [0.002, 0.004]}]);
    }))
    .unwrap();
    let runs = varied.runs().unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[1].1.canonical["long"]["stop_loss_all"], 0.004);
    assert_eq!(runs[1].1.canonical["long"]["add"]["max_lots"], 4);
    // A side with nothing but the rules of the whole position still has a way out.
    assert!(
        compile(&base(&|q| {
            q["long"] = json!({"entry": "m.hour == 3", "stop_loss_all": 0.002});
        }))
        .is_ok()
    );
}

/// `entry_limit`: written with its defaults, counted in the result, and refused where an
/// order waiting has no place yet (the calls, `expected`).
#[test]
fn an_entry_by_a_limit_order_is_written_counted_and_refused_by_the_calls() {
    let (_root, view) = world();
    let query = |change: &dyn Fn(&mut Value)| {
        base(&|q| {
            q["long"] = json!({"entry": "m.hour != lag(m.hour, 1)", "max_bars": 3});
            q["short"] = json!({"entry": "m.minute_of_day == 600", "max_bars": 3});
            change(q);
        })
    };
    let market = compile(&query(&|_| {})).unwrap();
    assert!(market.canonical["long"].get("entry_limit").is_none());
    let limit = compile(&query(&|q| {
        q["long"]["entry_limit"] = json!({});
        q["short"]["entry_limit"] =
            json!({"from": "mid", "offset": "m.spread / m.close", "bars": 2, "beyond": 0.00001});
    }))
    .unwrap();
    assert_eq!(
        limit.canonical["long"]["entry_limit"],
        json!({"from": "bid", "offset": 0.0, "bars": 1, "beyond": 0.0})
    );
    assert_eq!(
        limit.canonical["short"]["entry_limit"],
        json!({"from": "mid", "offset": "m.spread / m.close", "bars": 2, "beyond": 0.00001})
    );
    assert_eq!(compile(&limit.canonical).unwrap().id, limit.id);
    let (before, after) = (run(&view, &market).unwrap(), run(&view, &limit).unwrap());
    assert!(before.get("limit_orders").is_none());
    let (orders, unfilled) = (
        after["limit_orders"].as_u64().unwrap(),
        after["limit_unfilled"].as_u64().unwrap(),
    );
    let filled =
        after["total_rows"].as_u64().unwrap() + u64::from(!after["open_position"].is_null());
    // The level swings: some orders are filled, and every order is filled, taken off, or
    // still waiting at the end.
    assert!(filled > 0 && orders >= filled + unfilled, "{after}");
    assert!(orders - filled - unfilled <= after["unfilled"].as_u64().unwrap());
    for wrong in [
        json!("bid"),
        json!({"from": "last"}),
        json!({"offset": -0.001}),
        json!({"bars": 0}),
        json!({"beyond": 1}),
        json!({"price": 150}),
    ] {
        let error = compile(&query(&|q| q["long"]["entry_limit"] = wrong.clone()))
            .err()
            .unwrap();
        assert!(error.message.contains("entry_limit"), "{}", error.message);
    }
    let error = compile(&query(&|q| {
        q["long"]["entry_limit"] = json!({});
        q["expected"] = json!(true);
    }))
    .err()
    .unwrap();
    assert!(error.message.contains("expected"), "{}", error.message);
    let error = calls(&view, &limit).err().unwrap();
    assert_eq!(error.code, "QQL_INVALID_QUERY");
    assert!(error.message.contains("売買の合図"), "{}", error.message);
    // The names of `vary` are read in it: a distance, and a count that stays whole.
    let varied = qrp_qql::fx_trial_vary::compile(&query(&|q| {
        q["kind"] = json!("fx_trial_vary");
        q["long"]["entry_limit"] = json!({"offset": "off", "bars": "wait"});
        q["vary"] = json!([
            {"name": "off", "values": [0, 0.0001]},
            {"name": "wait", "values": [1, 3]},
        ]);
    }))
    .unwrap();
    assert_eq!(
        varied.runs().unwrap()[3].1.canonical["long"]["entry_limit"],
        json!({"from": "bid", "offset": 0.0001, "bars": 3, "beyond": 0.0})
    );
}

/// `entry_stop`: written with its defaults, counted in the result, and refused where an
/// order waiting has no place yet (the calls, `expected`) or where it goes with `entry_limit`.
#[test]
fn an_entry_by_a_stop_order_is_written_counted_and_refused_by_the_calls() {
    let (_root, view) = world();
    let query = |change: &dyn Fn(&mut Value)| {
        base(&|q| {
            q["long"] = json!({"entry": "m.hour != lag(m.hour, 1)", "max_bars": 3});
            q["short"] = json!({"entry": "m.minute_of_day == 600", "max_bars": 3});
            change(q);
        })
    };
    let market = compile(&query(&|_| {})).unwrap();
    assert!(market.canonical["long"].get("entry_stop").is_none());
    let stop = compile(&query(&|q| {
        q["long"]["entry_stop"] = json!({"level": "m.close * 1.0002"});
        q["short"]["entry_stop"] = json!({"level": 140.5, "bars": 2});
    }))
    .unwrap();
    assert_eq!(
        stop.canonical["long"]["entry_stop"],
        json!({"level": "m.close * 1.0002", "bars": 1})
    );
    assert_eq!(
        stop.canonical["short"]["entry_stop"],
        json!({"level": 140.5, "bars": 2})
    );
    assert_eq!(compile(&stop.canonical).unwrap().id, stop.id);
    let (before, after) = (run(&view, &market).unwrap(), run(&view, &stop).unwrap());
    assert!(before.get("stop_orders").is_none() && after.get("limit_orders").is_none());
    let (orders, unfilled) = (
        after["stop_orders"].as_u64().unwrap(),
        after["stop_unfilled"].as_u64().unwrap(),
    );
    let filled =
        after["total_rows"].as_u64().unwrap() + u64::from(!after["open_position"].is_null());
    // The price swings: some orders are filled, and every order is filled, taken off, or
    // still waiting at the end.
    assert!(filled > 0 && orders >= filled + unfilled, "{after}");
    assert!(orders - filled - unfilled <= after["unfilled"].as_u64().unwrap());
    for wrong in [
        json!("m.close"),
        json!({}),
        json!({"level": 0}),
        json!({"level": -1.0}),
        json!({"level": "m.close", "bars": 0}),
        json!({"level": "m.close", "offset": 0.1}),
        json!({"level": ""}),
    ] {
        let error = compile(&query(&|q| q["long"]["entry_stop"] = wrong.clone()))
            .err()
            .unwrap();
        assert!(error.message.contains("entry_stop"), "{}", error.message);
    }
    // The price of a confirmed swing is a level: known at the close it is confirmed at.
    let swing = compile(&query(&|q| {
        q["long"]["entry_stop"] = json!({"level": "swing_price(m.high, m.low, 3, 1)", "bars": 3});
    }))
    .unwrap();
    let swung = run(&view, &swing).unwrap();
    assert!(swung["stop_orders"].as_u64().unwrap() > 0, "{swung}");
    // A level that reads ahead is refused like any other condition's.
    assert!(
        compile(&query(&|q| {
            q["long"]["entry_stop"] = json!({"level": "lead(m.close, 1)"});
        }))
        .is_err()
    );
    let error = compile(&query(&|q| {
        q["long"]["entry_stop"] = json!({"level": "m.close"});
        q["long"]["entry_limit"] = json!({});
    }))
    .err()
    .unwrap();
    assert!(error.message.contains("entry_stop"), "{}", error.message);
    let error = compile(&query(&|q| {
        q["long"]["entry_stop"] = json!({"level": "m.close"});
        q["expected"] = json!(true);
    }))
    .err()
    .unwrap();
    assert!(error.message.contains("expected"), "{}", error.message);
    let error = calls(&view, &stop).err().unwrap();
    assert_eq!(error.code, "QQL_INVALID_QUERY");
    assert!(error.message.contains("売買の合図"), "{}", error.message);
    // The names of `vary` are read in the level.
    let varied = qrp_qql::fx_trial_vary::compile(&query(&|q| {
        q["kind"] = json!("fx_trial_vary");
        q["long"]["entry_stop"] = json!({"level": "m.close * (1 + off)", "bars": "wait"});
        q["vary"] = json!([
            {"name": "off", "values": [0, 0.0001]},
            {"name": "wait", "values": [1, 3]},
        ]);
    }))
    .unwrap();
    assert_eq!(
        varied.runs().unwrap()[3].1.canonical["long"]["entry_stop"],
        json!({"level": "m.close * (1 + (0.0001))", "bars": 3})
    );
}

/// Trials run together (`fx_trial_vary`) have safe points between them: with every room
/// taken by the job and its lane, a judgment of today's that waits gets a room at once, not
/// when the trials are over, and the rows are the same.
#[test]
fn trials_run_together_give_a_room_to_a_judgment_that_waits() {
    use qrp_data::schedule::{Priority, Scheduler, Weight};
    let (_root, view) = world_of(20 * 1440);
    let trials: Vec<_> = (1..=600)
        .map(|held| {
            compile(&base(&|q| {
                q["frame"] = json!("m1");
                q["long"]["max_bars"] = json!(held);
            }))
            .unwrap()
        })
        .collect();
    let trials: Vec<_> = trials.iter().collect();
    let mut alone = Vec::new();
    briefs(
        &view,
        &trials,
        trials.len(),
        false,
        None,
        None,
        &mut |row| alone.push(row),
    )
    .unwrap();
    // Two rooms: the job's own thread and one lane.
    let scheduler = Scheduler::new(2);
    let job = scheduler.submit(Priority::Batch, Weight::Heavy);
    let (rows, paused) = job
        .run(|ticket| {
            let mut rows = Vec::new();
            briefs(
                &view,
                &trials,
                trials.len(),
                false,
                None,
                None,
                &mut |row| {
                    // At the first row the judgment comes, and this thread waits for it to
                    // begin: it begins when the lane, still working, pauses for it.
                    if rows.is_empty() {
                        let mut live = scheduler.submit(Priority::Live, Weight::Light);
                        std::thread::spawn(move || live.wait().unwrap())
                            .join()
                            .unwrap();
                    }
                    rows.push(row);
                },
            )
            .unwrap();
            (rows, ticket.paused())
        })
        .unwrap();
    assert_eq!(rows, alone);
    assert!(paused > std::time::Duration::ZERO, "{paused:?}");
}

/// A measurement, not a check: where the time of a search over few bars goes (an `h4` frame
/// over about 1.1 million one-minute bars, six names, 250 points).
/// `cargo nextest run --release -p qrp-qql --run-ignored only -E 'test(a_search_over_few_bars)' --no-capture`
#[test]
#[ignore = "a measurement, not a check"]
fn a_search_over_few_bars_is_timed() {
    use std::time::Instant;
    let began = Instant::now();
    let (_root, view) = world_of(1_130_000);
    eprintln!("world: {:?}", began.elapsed());
    let asked = json!({
        "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "h4",
        "from": "2024-03-10", "to": "2026-04-01", "slippage_bps": 0,
        "let": {
            "up": "m.close - lag(m.close, 1)",
            "gain": "rolling_mean(max(up, 0), n)",
            "loss": "rolling_mean(max(0 - up, 0), n)",
            "rsi": "100 * gain / (gain + loss)",
            "trend": "ema(d1.close, slow, start=first)",
            "range": "rolling_mean(m.high - m.low, a)",
        },
        "long": {"entry": "rsi < level & d1.close > trend", "exit": "rsi > 100 - level",
            "stop_loss": "range / m.close * k", "max_bars": "held"},
        "short": {"entry": "rsi > 100 - level & d1.close < trend", "exit": "rsi < level",
            "stop_loss": "range / m.close * k", "max_bars": "held"},
        "vary": [
            {"name": "n", "from": 3, "to": 30, "whole": true},
            {"name": "slow", "from": 10, "to": 100, "whole": true},
            {"name": "a", "from": 5, "to": 40, "whole": true},
            {"name": "level", "from": 10.0, "to": 45.0},
            {"name": "k", "from": 0.5, "to": 4.0},
            {"name": "held", "from": 4, "to": 60, "whole": true},
        ],
        "sample": {"runs": 250, "seed": 1},
    });
    for round in 0..3 {
        let began = Instant::now();
        let vary = qrp_qql::fx_trial_vary::compile(&asked).unwrap();
        let compiled = began.elapsed();
        let made = vary.runs().unwrap();
        let trials: Vec<_> = made.iter().map(|(_, trial)| trial).collect();
        let time = |trials: &[&qrp_qql::fx_trial::FxTrial]| {
            let began = Instant::now();
            let mut rows = 0;
            briefs(&view, trials, trials.len(), true, None, None, &mut |_| {
                rows += 1
            })
            .unwrap();
            (rows, began.elapsed())
        };
        let one = time(&trials[..1]);
        let all = time(&trials);
        eprintln!(
            "round {round}: compile {} runs {compiled:?}, briefs of 1 {:?}, of {} {:?}",
            trials.len(),
            one.1,
            all.0,
            all.1
        );
    }
}

/// A measurement, not a check: runs whose rules read many swing points.
#[test]
#[ignore = "a measurement, not a check"]
fn runs_that_read_many_swing_points_are_timed() {
    use std::time::Instant;
    let (_root, view) = world_of(1_130_000);
    for (frame, vary) in [("m15", "w"), ("m15", "k"), ("h1", "w"), ("h1", "k")] {
        let mut lets = serde_json::Map::new();
        for nth in 1..=6 {
            lets.insert(
                format!("p{nth}"),
                json!(format!("swing_price(m.high, m.low, k, {nth})")),
            );
            lets.insert(
                format!("s{nth}"),
                json!(format!("swing_side(m.high, m.low, k, {nth})")),
            );
            lets.insert(
                format!("b{nth}"),
                json!(format!("swing_bars(m.high, m.low, k, {nth})")),
            );
        }
        lets.insert("open".into(), json!("swing_open(m.high, m.low, k)"));
        let mut asked = json!({
            "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": frame,
            "from": "2024-03-10", "to": "2026-04-01", "slippage_bps": 0,
            "let": lets,
            "long": {"entry": "s1 < 0 & p1 > p3 & p2 > p4 & p3 > p5 & p4 > p6 & s2 > 0 & b1 < 20 & b2 < 60 & b3 < 90 & m.close > p2 & open > p2 & s3 < 0 & s4 > 0 & s5 < 0 & s6 > 0 & b4 + b5 + b6 > 0",
                "stop_loss": "w", "max_bars": 24},
        });
        asked["vary"] = if vary == "w" {
            asked["let"]
                .as_object_mut()
                .unwrap()
                .values_mut()
                .for_each(|text| *text = json!(text.as_str().unwrap().replace(", k", ", 3")));
            json!([{"name": "w", "from": 0.001, "to": 0.01}])
        } else {
            asked["long"]["stop_loss"] = json!(0.004);
            json!([{"name": "k", "from": 2, "to": 60, "whole": true}])
        };
        asked["sample"] = json!({"runs": 50, "seed": 1});
        let began = Instant::now();
        let varied = qrp_qql::fx_trial_vary::compile(&asked).unwrap();
        let compiled = began.elapsed();
        let made = varied.runs().unwrap();
        let trials: Vec<_> = made.iter().map(|(_, trial)| trial).collect();
        let began = Instant::now();
        briefs(&view, &trials, trials.len(), true, None, None, &mut |_| {}).unwrap();
        eprintln!(
            "{frame} vary {vary}: compile {} runs {compiled:?}, briefs {:?}",
            trials.len(),
            began.elapsed()
        );
    }
}

/// A measurement, not a check: the rules of a script on disk (`QRP_TIMED_SCRIPT` names it),
/// one number of it varied at a time.
#[test]
#[ignore = "a measurement, not a check"]
fn the_rules_of_a_script_are_timed() {
    use std::time::Instant;
    let Ok(path) = std::env::var("QRP_TIMED_SCRIPT") else {
        return;
    };
    let script = qrp_strategy::fx_script::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    let (_root, view) = world_of(1_130_000);
    let written = Value::Object(script.trial_keys()).to_string();
    for (from, to, vary) in [
        (
            "m.low, 21,",
            "m.low, width,",
            json!({"name": "width", "from": 10, "to": 40, "whole": true}),
        ),
        (
            ">= 0.006",
            ">= tall",
            json!({"name": "tall", "from": 0.003, "to": 0.012}),
        ),
        (
            "* 0.8\"",
            "* near\"",
            json!({"name": "near", "from": 0.4, "to": 1.6}),
        ),
    ] {
        let mut asked: Value = serde_json::from_str(&written.replace(from, to)).unwrap();
        asked["kind"] = json!("fx_trial_vary");
        asked["asset"] = json!("gmo.fx.usdjpy.m1");
        asked["from"] = json!("2025-03-10");
        asked["to"] = json!("2026-03-10");
        asked["slippage_bps"] = json!(0);
        asked["vary"] = json!([vary]);
        let runs: u32 = std::env::var("QRP_TIMED_RUNS").map_or(100, |n| n.parse().unwrap());
        asked["sample"] = json!({"runs": runs, "seed": 1});
        let began = Instant::now();
        let varied = qrp_qql::fx_trial_vary::compile(&asked).unwrap();
        let compiled = began.elapsed();
        let made = varied.runs().unwrap();
        let trials: Vec<_> = made.iter().map(|(_, trial)| trial).collect();
        let began = Instant::now();
        let mut trades = 0;
        // What the rows say, as one number: the same rules and bars give the same one.
        let mut said = std::collections::hash_map::DefaultHasher::new();
        briefs(&view, &trials, trials.len(), true, None, None, &mut |row| {
            trades += row["summary"]["all"]["trades"].as_i64().unwrap_or(0);
            std::hash::Hash::hash(&row.to_string(), &mut said);
        })
        .unwrap();
        eprintln!("rows say {:x}", std::hash::Hasher::finish(&said));
        eprintln!(
            "{to}: compile {} runs {compiled:?}, briefs {:?}, trades {trades}",
            trials.len(),
            began.elapsed()
        );
    }
}

/// A limit order that waits: the rows tell the bar it was decided at apart from the bar it
/// was filled in, and `trade_stats.columns` read the first (what was known when the order
/// was put), not the bar before the fill.
#[test]
fn a_limit_entry_tells_the_bar_it_was_decided_at_apart_from_the_bar_it_was_filled_in() {
    let (_root, view) = world();
    let bars = m15(&view);
    let asked = compile(&base(&|q| {
        let hours: Vec<String> = (0..24)
            .map(|h| format!("m.minute_of_day == {}", h * 60))
            .collect();
        q["long"] = json!({"entry": hours.join(" | "),
            "entry_limit": {"offset": 0.0002, "bars": 6}, "max_bars": 2});
        q["trade_stats"] = json!({
            "columns": {"level": "m.close"},
            "group_by": ["waited_bars"],
            "agg": {"level": "sum(level)", "spread": "sum(decided_spread_pips)"},
        });
    }))
    .unwrap();
    let result = run(&view, &asked).unwrap();
    let column = |name: &str| {
        result["columns"]
            .as_array()
            .unwrap()
            .iter()
            .position(|c| c == name)
            .unwrap()
    };
    let (decided_time, waited, spread) = (
        column("decided_time"),
        column("waited_bars"),
        column("decided_spread_pips"),
    );
    let bar = |time: &Value| {
        bars.open_times
            .iter()
            .position(|o| jst(*o) == time.as_str().unwrap())
            .unwrap()
    };
    let pip = result["pip_size"].as_f64().unwrap();
    let mut by_hand: std::collections::BTreeMap<u64, (u64, f64, f64)> = Default::default();
    for t in result["rows"].as_array().unwrap() {
        let (entry, decided) = (bar(&t[0]), bar(&t[decided_time]));
        assert!(decided < entry);
        assert_eq!(
            t[waited].as_f64().unwrap() as u64 as usize,
            entry - decided - 1
        );
        // Decided on the hour, wherever it was filled.
        assert!(t[decided_time].as_str().unwrap().contains(":00+"), "{t}");
        let known = (bars.ask[3][decided] - bars.bid[3][decided]) / pip;
        assert!((t[spread].as_f64().unwrap() - known).abs() < 1e-9);
        let cell = by_hand
            .entry(t[waited].as_f64().unwrap() as u64)
            .or_default();
        cell.0 += 1;
        cell.1 += (bars.bid[3][decided] + bars.ask[3][decided]) / 2.0;
        cell.2 += known;
    }
    // Some were filled at once and some after a wait.
    assert!(by_hand.len() >= 2, "{by_hand:?}");
    assert!(by_hand.keys().any(|w| *w >= 1));
    let groups = result["trade_stats"]["rows"].as_array().unwrap();
    assert_eq!(groups.len(), by_hand.len());
    for group in groups {
        let (count, level, spread) = by_hand[&(group["waited_bars"].as_f64().unwrap() as u64)];
        assert_eq!(group["trades"], count);
        assert!(
            (group["level"].as_f64().unwrap() - level).abs() < 1e-6,
            "{group}"
        );
        assert!(
            (group["spread"].as_f64().unwrap() - spread).abs() < 1e-6,
            "{group}"
        );
    }
}

/// `until`: nothing from that time on is read. Whatever the bars after it are, the result is
/// the same; a position still open there is left open, as at the end of the data. The runs
/// of a search with `hold` are trials with `until` where the stretch held begins, so no bar
/// of the stretch held tells in a number the search chooses by.
#[test]
fn nothing_after_until_tells_in_a_trial_or_in_the_runs_of_a_search_that_holds() {
    // Two worlds, the same up to 2024-03-04 00:00 in Japan and different from there on.
    let wall = (i64::from(Date::parse("2024-03-04").unwrap().0) * 1440 - 9 * 60) * FX_MINUTE_MICROS;
    let world_with = |shift: f64| {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let mut bars = minute_bars(0..8 * 1440);
        for (at, bar) in bars.iter_mut().enumerate() {
            if bar.open_time >= wall {
                // Another path from the wall on: a drift, and a swing of another length.
                let moved = shift * (1.0 + (at as f64 / 41.0).sin());
                bar.bid = bar.bid.map(|p| p + moved);
                bar.ask = bar.ask.map(|p| p + moved);
            }
        }
        let mut ingest = plane.ingest().unwrap();
        ingest.add_fx_bars("USD_JPY", &bars).unwrap();
        ingest.publish().unwrap();
        (root, plane.open_view().unwrap())
    };
    let (_a, calm) = world_with(0.0);
    let (_b, moved) = world_with(0.9);
    // Positions held for long, a limit order that waits, a stop and a take: all of them are
    // still at work where the wall is.
    let rules = |q: &mut Value| {
        q["from"] = json!("2024-02-29T06:00");
        q["to"] = json!("2024-03-04");
        q["let"] = json!({"mean": "rolling_mean(m.close, n)"});
        q["long"] = json!({"entry": "m.close < mean", "entry_limit": {}, "stop_loss": 0.004,
            "take_profit": 0.006, "max_bars": 300});
        q["short"] = json!({"entry": "m.close > mean", "stop_loss": 0.004, "max_bars": 300});
    };
    let one = |until: bool| {
        compile(&base(&|q| {
            rules(q);
            q["let"]["mean"] = json!("rolling_mean(m.close, 20)");
            if until {
                q["until"] = json!("2024-03-04");
            }
        }))
        .unwrap()
    };
    let told = |view: &View, trial: &qrp_qql::fx_trial::FxTrial| {
        let mut result = run(view, trial).unwrap();
        // The view's own number is not of the trial.
        result.as_object_mut().unwrap().remove("view_number");
        result
    };
    // Without `until` the bars after the period do tell (a position is followed over them).
    assert_ne!(told(&calm, &one(false)), told(&moved, &one(false)));
    let walled = told(&calm, &one(true));
    assert_eq!(walled, told(&moved, &one(true)));
    assert_eq!(one(true).canonical["until"], "2024-03-04T00:00+09:00");
    assert!(
        walled["summary"]["all"]["trades"].as_u64().unwrap() > 0,
        "{walled}"
    );
    // A time before the end of the period is refused.
    let refused = compile(&base(&|q| {
        rules(q);
        q["let"]["mean"] = json!("rolling_mean(m.close, 20)");
        q["until"] = json!("2024-03-03");
    }))
    .err()
    .expect("an `until` before `to` is refused");
    assert!(refused.message.contains("until"), "{}", refused.message);

    // The runs of a search that holds from the wall on: the same rows in both worlds.
    let mut asked = base(&|q| {
        rules(q);
        q["to"] = json!("2024-03-07");
    });
    asked["kind"] = json!("fx_trial_vary");
    asked["vary"] = json!([{"name": "n", "from": 5, "to": 60, "whole": true}]);
    asked["sample"] = json!({"runs": 20, "seed": 1});
    asked["narrow"] = json!({"by": "mean_return", "runs": 10, "min_trades": 1});
    asked["hold"] = json!({"from": "2024-03-04"});
    let varied = qrp_qql::fx_trial_vary::compile(&asked).unwrap();
    assert_eq!(varied.canonical["to"], "2024-03-07T00:00+09:00");
    assert!(varied.canonical.get("until").is_none());
    let made = varied.runs().unwrap();
    let trials: Vec<_> = made.iter().map(|(_, trial)| trial).collect();
    assert_eq!(trials[0].canonical["until"], "2024-03-04T00:00+09:00");
    let rows = |view: &View| {
        let mut rows = Vec::new();
        briefs(view, &trials, trials.len(), true, None, None, &mut |row| {
            rows.push(row)
        })
        .unwrap();
        rows
    };
    let searched = rows(&calm);
    assert_eq!(searched, rows(&moved));
    assert!(
        searched
            .iter()
            .any(|row| row["summary"]["all"]["trades"].as_u64().unwrap_or(0) > 0),
        "{searched:?}"
    );
}

/// A measurement (run by hand, with `QRP_TIMED_SCRIPT` a script's path): how long making the
/// runs of a search of the script's rules takes, before any bar is read.
#[test]
#[ignore = "a measurement, not a check"]
fn the_runs_of_a_search_of_a_script_are_made_in_time() {
    let Ok(path) = std::env::var("QRP_TIMED_SCRIPT") else {
        return;
    };
    let script = qrp_strategy::fx_script::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    let written = Value::Object(script.trial_keys()).to_string();
    let mut asked: Value = serde_json::from_str(&written.replace(">= 0.006", ">= tall")).unwrap();
    asked["kind"] = json!("fx_trial_vary");
    asked["asset"] = json!("gmo.fx.usdjpy.m1");
    asked["from"] = json!("2025-03-10");
    asked["to"] = json!("2026-03-10");
    asked["slippage_bps"] = json!(0);
    asked["vary"] = json!([{"name": "tall", "from": 0.003, "to": 0.012}]);
    let runs: u32 = std::env::var("QRP_TIMED_RUNS").map_or(100, |n| n.parse().unwrap());
    asked["sample"] = json!({"runs": runs, "seed": 1});
    let began = std::time::Instant::now();
    let varied = qrp_qql::fx_trial_vary::compile(&asked).unwrap();
    eprintln!("{} runs made in {:?}", varied.points.len(), began.elapsed());
}

/// `hours` on the clock of another land: in winter London is nine hours behind Japan and
/// New York fourteen, so the same trades as the hours written on Japan's clock.
#[test]
fn the_hours_on_a_zones_clock_are_those_of_japans_moved_by_the_zones_distance() {
    let (_root, view) = world();
    let trial = |hours: Value| {
        let compiled = compile(&base(&|q| {
            q["long"] = json!({"entry": "m.close > 0", "max_bars": 600});
            q["hours"] = hours.clone();
        }))
        .unwrap();
        let canonical = compiled.canonical["hours"].clone();
        (run(&view, &compiled).unwrap(), canonical)
    };
    let (japan, _) = trial(json!({"entry_jst": [["10:00", "12:00"]], "flat_jst": "13:00"}));
    assert!(japan["summary"]["all"]["trades"].as_u64().unwrap() >= 2);
    for local in [
        json!({"zone": "Europe/London", "entry": [["01:00", "03:00"]], "flat": "04:00"}),
        json!({"zone": "America/New_York", "entry": [["20:00", "22:00"]], "flat": "23:00"}),
    ] {
        let (zoned, canonical) = trial(local.clone());
        assert_eq!(canonical, local);
        for key in ["summary", "trades", "outside_hours"] {
            assert_eq!(zoned[key], japan[key], "{key} {local}");
        }
    }
    // A zone before its rules, and a zone not offered, are refused.
    for wrong in [
        base(&|q| {
            q["from"] = json!("1995-06-01T06:00");
            q["hours"] = json!({"zone": "Europe/London", "flat": "04:00"});
        }),
        base(&|q| q["hours"] = json!({"zone": "Asia/Tokyo", "flat": "04:00"})),
    ] {
        assert_eq!(
            compile(&wrong).err().map(|refusal| refusal.code),
            Some("QQL_INVALID_QUERY")
        );
    }
}

/// A measurement, not a check: many runs over a year of minutes, timed, with the most memory
/// held (Linux). The rows are let go once read, as the Service takes them.
/// `cargo nextest run --release -p qrp-qql --run-ignored only -E 'test(many_runs_over_a_year)' --no-capture`
#[test]
#[ignore = "a measurement, not a check"]
fn many_runs_over_a_year_of_minutes_are_timed() {
    use std::time::Instant;
    let hwm = || {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("VmHWM"))
                    .map(str::to_owned)
            })
            .unwrap_or_default()
    };
    let (_root, view) = world_of(375_000);
    eprintln!("world {}", hwm());
    for runs in [2_000, 10_000] {
        let asked = json!({
            "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "m1",
            "from": "2024-02-29", "to": "2025-03-01", "slippage_bps": 0,
            "let": {"fast": "rolling_mean(m.close, n)", "slow": "rolling_mean(m.close, w)"},
            "long": {"entry": "fast > slow", "exit": "fast < slow", "stop_loss": "k"},
            "vary": [
                {"name": "n", "from": 5, "to": 60, "whole": true},
                {"name": "w", "from": 61, "to": 480, "whole": true},
                {"name": "k", "from": 0.0005, "to": 0.01},
            ],
            "sample": {"runs": runs, "seed": 1},
        });
        let vary = qrp_qql::fx_trial_vary::compile(&asked).unwrap();
        let made = vary.runs().unwrap();
        let trials: Vec<_> = made.iter().map(|(_, trial)| trial).collect();
        let began = Instant::now();
        let mut rows = Vec::new();
        briefs(&view, &trials, trials.len(), true, None, None, &mut |row| {
            rows.push(row["summary"]["all"]["trades"].clone())
        })
        .unwrap();
        let bytes = rows.len() * 16;
        eprintln!(
            "runs {} rows {} in {:?}, rows ~{} KB, {}",
            trials.len(),
            rows.len(),
            began.elapsed(),
            bytes / 1024,
            hwm()
        );
    }
}

/// The rows of a sweep (the long windows summed as running totals) are the same whatever
/// the chunks of bars they are worked out in and whichever trials are worked out together:
/// the same on a machine of any number of threads.
#[test]
fn the_rows_of_a_sweep_do_not_depend_on_the_chunks_or_the_groups() {
    let (_root, view) = world_of(6_000);
    let asked = json!({
        "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "m1",
        "from": "2024-02-29T08:00", "to": "2024-03-05", "slippage_bps": 0,
        "let": {"fast": "rolling_mean(m.close, n)", "slow": "rolling_mean(m.close, w)"},
        "long": {"entry": "fast > slow", "exit": "fast < slow", "stop_loss": 0.003},
        "short": {"entry": "fast < slow", "exit": "fast > slow", "max_bars": 90},
        "vary": [
            {"name": "n", "values": [9, 12, 20]},
            {"name": "w", "values": [30, 75, 200]},
        ],
    });
    let vary = qrp_qql::fx_trial_vary::compile(&asked).unwrap();
    let made = vary.block(0, &vary.points).unwrap();
    let trials: Vec<_> = made.iter().map(|(_, trial)| trial).collect();
    let rows_of = |some: &[&qrp_qql::fx_trial::FxTrial], chunk: usize| {
        let mut rows = Vec::new();
        qrp_qql::fx_search::with_chunk_bars(chunk, || {
            qrp_dsl::with_running_sums(true, || {
                briefs(&view, some, some.len(), false, None, None, &mut |row| {
                    rows.push(row)
                })
            })
        })
        .unwrap();
        rows
    };
    let at_once = rows_of(&trials, usize::MAX);
    let trades: u64 = at_once
        .iter()
        .filter_map(|row| row["summary"]["all"]["trades"].as_u64())
        .sum();
    assert!(trades > 50, "{trades}");
    for chunk in [7, 64, 1000, 4096] {
        assert!(rows_of(&trials, chunk) == at_once, "chunks of {chunk}");
    }
    // Each trial alone, and the trials three at a time.
    for (at, trial) in trials.iter().enumerate() {
        assert!(rows_of(&[trial], 500)[0] == at_once[at], "trial {at} alone");
    }
    for (k, three) in trials.chunks(3).enumerate() {
        assert!(
            rows_of(three, 300)[..] == at_once[k * 3..k * 3 + 3],
            "group {k}"
        );
    }
}

/// A sweep that reads the Data Plane's 1-minute bars where they are (the bars of one file
/// after another, here those of two months) says what one that reads a copy of them says:
/// the rows and the days, with the hours, a stop and a take-profit in one bar, and the
/// costs that read the bar a trade was entered at, whatever the chunks.
#[test]
fn a_sweep_over_the_bars_where_they_are_says_what_one_over_a_copy_says() {
    let (_root, view) = world_of(6_000);
    let asked = json!({
        "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "m1",
        "from": "2024-02-29T08:00", "to": "2024-03-05", "slippage_bps": 1,
        "let": {"fast": "rolling_mean(m.close, n)", "slow": "rolling_mean(m.close, w)"},
        "long": {"entry": "fast > slow", "exit": "fast < slow", "stop_loss": 0.0004,
                 "take_profit": 0.0004},
        "short": {"entry": "fast < slow", "exit": "fast > slow", "max_bars": 2000},
        "hours": {"entry_jst": [["09:00", "03:00"]], "flat_jst": "05:30"},
        "vary": [
            {"name": "n", "values": [9, 20]},
            {"name": "w", "values": [30, 200]},
        ],
    });
    let vary = qrp_qql::fx_trial_vary::compile(&asked).unwrap();
    let made = vary.block(0, &vary.points).unwrap();
    let trials: Vec<_> = made.iter().map(|(_, trial)| trial).collect();
    let rows_of = |chunk: usize| {
        let mut rows = Vec::new();
        qrp_qql::fx_search::with_chunk_bars(chunk, || {
            qrp_dsl::with_running_sums(true, || {
                briefs(&view, &trials, trials.len(), true, None, None, &mut |row| {
                    rows.push(row)
                })
            })
        })
        .unwrap();
        rows
    };
    let copied = qrp_qql::fx_trial::with_bars_copied(|| rows_of(4096));
    let trades: u64 = copied
        .iter()
        .filter_map(|row| row["summary"]["all"]["trades"].as_u64())
        .sum();
    assert!(trades > 50, "{trades}");
    assert!(
        copied[0]["bar_days"]
            .as_array()
            .is_some_and(|days| days.len() > 2)
    );
    assert!(
        copied[0]["days"]
            .as_array()
            .is_some_and(|days| days.len() > 2)
    );
    for chunk in [7, 64, 1000, 4096, usize::MAX] {
        assert!(rows_of(chunk) == copied, "chunks of {chunk}");
    }
}

/// And a sweep over the bars of a longer frame where the files of the bars made ahead hold
/// them: what one over a copy of them says, whatever the chunks.
#[test]
fn a_sweep_over_the_bars_made_ahead_where_they_are_says_what_one_over_a_copy_says() {
    let (_root, view) = world_of(90_000);
    for frame in ["m5", "m15", "h1"] {
        let asked = json!({
            "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": frame,
            "from": "2024-02-29T08:00", "to": "2024-04-20", "slippage_bps": 1,
            "let": {"fast": "rolling_mean(m.close, n)", "slow": "rolling_mean(m.close, w)"},
            "long": {"entry": "fast > slow", "exit": "fast < slow", "stop_loss": 0.0004,
                     "take_profit": 0.0004},
            "short": {"entry": "fast < slow", "exit": "fast > slow", "max_bars": 50},
            "hours": {"entry_jst": [["09:00", "03:00"]], "flat_jst": "05:00"},
            "vary": [
                {"name": "n", "values": [2, 3]},
                {"name": "w", "values": [8, 20]},
            ],
        });
        let vary = qrp_qql::fx_trial_vary::compile(&asked).unwrap();
        let made = vary.block(0, &vary.points).unwrap();
        let trials: Vec<_> = made.iter().map(|(_, trial)| trial).collect();
        let rows_of = |chunk: usize| {
            let mut rows = Vec::new();
            qrp_qql::fx_search::with_chunk_bars(chunk, || {
                qrp_dsl::with_running_sums(true, || {
                    briefs(&view, &trials, trials.len(), true, None, None, &mut |row| {
                        rows.push(row)
                    })
                })
            })
            .unwrap();
            rows
        };
        let copied = qrp_qql::fx_trial::with_bars_copied(|| rows_of(4096));
        let trades: u64 = copied
            .iter()
            .filter_map(|row| row["summary"]["all"]["trades"].as_u64())
            .sum();
        assert!(trades > 50, "{frame} {trades}");
        for chunk in [7, 64, 1000, usize::MAX] {
            assert!(rows_of(chunk) == copied, "{frame}, chunks of {chunk}");
        }
    }
}

/// One trial over the 1-minute bars where the view holds them (files of two months) says
/// what it says over a copy of them, whatever the chunks: the trades, the summary, the
/// tables by month and by day, the table of the trades with its own columns and the
/// horizons. (`held_mb`, the estimate, counts no bar where none is held.)
#[test]
fn a_trial_over_the_bars_where_they_are_says_what_one_over_a_copy_says() {
    let (_root, view) = world_of(6_000);
    let plain = json!({
        "kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": "m1",
        "from": "2024-02-29T08:00", "to": "2024-03-05", "slippage_bps": 1,
        "let": {"fast": "rolling_mean(m.close, 9)", "slow": "rolling_mean(m.close, 30)",
                "range": "rolling_max(m.high, 20) - rolling_min(m.low, 20)"},
        "long": {"entry": "fast > slow", "exit": "fast < slow", "stop_loss": 0.0004,
                 "take_profit": 0.0004},
        "short": {"entry": "fast < slow", "exit": "fast > slow", "max_bars": 2000},
    });
    let mut full = plain.clone();
    full["long"]["stop_loss"] = json!("range / m.close");
    full["long"]["stop_trail"] = json!("range / m.close / 2");
    full["hours"] = json!({"entry_jst": [["09:00", "03:00"]], "flat_jst": "05:30"});
    full["horizons"] = json!([5, 60]);
    full["trade_stats"] = json!({
        "group_by": ["side", "reason"],
        "agg": {"pips": "sum(pips)", "wide": "mean(range)"},
        "columns": {"range": "range"},
    });
    for asked in [plain, full] {
        let trial = compile(&asked).unwrap();
        let said = |chunk: usize| {
            let mut result =
                qrp_qql::fx_search::with_chunk_bars(chunk, || run(&view, &trial)).unwrap();
            result.as_object_mut().unwrap().remove("held_mb");
            result
        };
        let copied = qrp_qql::fx_trial::with_bars_copied(|| said(4096));
        assert!(
            copied["summary"]["all"]["trades"].as_u64() > Some(20),
            "{}",
            copied["summary"]
        );
        for chunk in [7, 64, 1000, 4096, usize::MAX] {
            assert!(said(chunk) == copied, "chunks of {chunk}");
        }
    }
}

/// And over the bars of a longer frame where the files of the bars made ahead hold them
/// (5-minute, 15-minute and hourly bars, files of four months): what it says over a copy
/// of them, whatever the chunks, with the minutes inside a bar read when a stop and a
/// take-profit are both in its range.
#[test]
fn a_trial_over_the_bars_made_ahead_where_they_are_says_what_one_over_a_copy_says() {
    let (_root, view) = world_of(90_000);
    for (frame, made) in [
        ("m5", FxFrame::M5),
        ("m15", FxFrame::M15),
        ("h1", FxFrame::H1),
    ] {
        let runs = view.fx_bars_made_ahead("USD_JPY", made, 0).unwrap();
        assert_eq!(runs.len(), 4, "{frame}");
        let mut asked = json!({
            "kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": frame,
            "from": "2024-02-29T08:00", "to": "2024-04-20", "slippage_bps": 1,
            "let": {"fast": "rolling_mean(m.close, 3)", "slow": "rolling_mean(m.close, 8)",
                    "range": "rolling_max(m.high, 5) - rolling_min(m.low, 5)"},
            "long": {"entry": "fast > slow", "exit": "fast < slow", "stop_loss": 0.0004,
                     "take_profit": 0.0004},
            "short": {"entry": "fast < slow", "exit": "fast > slow", "max_bars": 50},
            "horizons": [2, 12],
            "trade_stats": {
                "group_by": ["side", "reason"],
                "agg": {"pips": "sum(pips)", "wide": "mean(range)"},
                "columns": {"range": "range"},
            },
        });
        for hours in [false, true] {
            if hours {
                asked["hours"] = json!({"entry_jst": [["09:00", "03:00"]], "flat_jst": "05:00"});
            }
            let trial = compile(&asked).unwrap();
            let said = |chunk: usize| {
                let mut result =
                    qrp_qql::fx_search::with_chunk_bars(chunk, || run(&view, &trial)).unwrap();
                result.as_object_mut().unwrap().remove("held_mb");
                result
            };
            let copied = qrp_qql::fx_trial::with_bars_copied(|| said(4096));
            assert!(
                copied["summary"]["all"]["trades"].as_u64() > Some(20),
                "{frame} {}",
                copied["summary"]
            );
            for chunk in [7, 64, 1000, usize::MAX] {
                assert!(said(chunk) == copied, "{frame}, chunks of {chunk}");
            }
        }
    }
}

/// A measurement, not a check: one trial over the bars of each frame made ahead, over a
/// copy of them (the first read makes it, the next reads have it kept) and where the
/// files hold them. `QRP_MINUTES`: the minutes of the world (a year: 375,000).
#[test]
#[ignore = "a measurement, not a check"]
fn how_long_a_trial_over_a_longer_frame_takes() {
    use std::time::Instant;
    let minutes = std::env::var("QRP_MINUTES").map_or(375_000, |m| m.parse().unwrap());
    let (_root, view) = world_of(minutes);
    for frame in ["m5", "m15", "h1"] {
        let asked = json!({
            "kind": "fx_trial", "asset": "gmo.fx.usdjpy.m1", "frame": frame,
            "from": "2024-02-29", "to": "2099-01-01", "slippage_bps": 0,
            "let": {"fast": "rolling_mean(m.close, 20)", "slow": "rolling_mean(m.close, 100)"},
            "long": {"entry": "fast > slow", "exit": "fast < slow"},
            "short": {"entry": "fast < slow", "exit": "fast > slow"},
        });
        let trial = compile(&asked).unwrap();
        let timed = || {
            let began = Instant::now();
            let result = run(&view, &trial).unwrap();
            (
                began.elapsed().as_secs_f64() * 1e3,
                result["summary"]["all"]["trades"].clone(),
            )
        };
        let copied: Vec<_> = (0..4)
            .map(|_| qrp_qql::fx_trial::with_bars_copied(timed))
            .collect();
        let there: Vec<_> = (0..4).map(|_| timed()).collect();
        assert_eq!(copied[0].1, there[0].1);
        let ms = |runs: &[(f64, Value)]| {
            runs.iter()
                .map(|(ms, _)| format!("{ms:.1}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        println!(
            "{frame}: trades {} | copied ms {} | where they are ms {}",
            there[0].1,
            ms(&copied),
            ms(&there)
        );
    }
}

/// A measurement, not a check: where the time of a run over a year of minutes goes — the
/// same runs with the windows varied (each run works out its own means) and with only the
/// stop varied (the means are worked out once).
#[test]
#[ignore = "a measurement, not a check"]
fn where_the_time_of_a_run_over_a_year_goes() {
    use std::time::Instant;
    let minutes = std::env::var("QRP_MINUTES").map_or(375_000, |m| m.parse().unwrap());
    let runs = std::env::var("QRP_RUNS").map_or(200, |m| m.parse().unwrap());
    let (_root, view) = world_of(minutes);
    for (label, vary) in [
        (
            "stop only",
            json!([{"name": "k", "from": 0.0005, "to": 0.01}]),
        ),
        (
            "windows",
            json!([
                {"name": "n", "from": 5, "to": 60, "whole": true},
                {"name": "w", "from": 300, "to": 900, "whole": true},
            ]),
        ),
    ] {
        let asked = json!({
            "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "m1",
            "from": "2024-02-29", "to": "2025-03-01", "slippage_bps": 0,
            "let": {"fast": "rolling_mean(m.close, n)", "slow": "rolling_mean(m.close, w)"},
            "long": {"entry": "fast > slow", "exit": "fast < slow", "stop_loss": "k"},
            "vary": vary,
            "sample": {"runs": runs, "seed": 1},
        });
        let mut asked = asked;
        if label == "windows" {
            asked["long"]["stop_loss"] = json!(0.003);
        } else {
            asked["let"] =
                json!({"fast": "rolling_mean(m.close, 20)", "slow": "rolling_mean(m.close, 400)"});
        }
        let vary = qrp_qql::fx_trial_vary::compile(&asked).unwrap();
        let made = vary.runs().unwrap();
        let trials: Vec<_> = made.iter().map(|(_, trial)| trial).collect();
        for (running, sums) in [(false, "windows alone"), (true, "running totals")] {
            for (days, of) in [(false, "no days"), (true, "days")] {
                let began = Instant::now();
                let mut rows = 0;
                qrp_dsl::with_running_sums(running, || {
                    briefs(&view, &trials, trials.len(), days, None, None, &mut |_| {
                        rows += 1
                    })
                })
                .unwrap();
                eprintln!(
                    "{label} {sums} {of}: {} runs in {:?}",
                    rows,
                    began.elapsed()
                );
            }
        }
    }
}

/// A measurement, not a check: the memory a varied trial written on disk (`QRP_VARY_QUERY`
/// names it) holds once compiled (s47's grid of 10,000 runs: 4.1 GB before the runs shared
/// their programs, 0.28 GB after; 2026-12-06).
#[test]
#[ignore = "a measurement, not a check"]
fn the_memory_of_a_varied_trial_compiled_is_measured() {
    let Ok(path) = std::env::var("QRP_VARY_QUERY") else {
        return;
    };
    let rss = || {
        let text = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        text.lines()
            .find(|l| l.starts_with("VmRSS:"))
            .map(|l| l.to_string())
            .unwrap_or_default()
    };
    let asked: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    eprintln!("before: {}", rss());
    let began = std::time::Instant::now();
    let varied = qrp_qql::fx_trial_vary::compile(&asked).unwrap();
    eprintln!(
        "{} runs compiled in {:?}: {}",
        varied.points.len(),
        began.elapsed(),
        rss()
    );
}

#[test]
fn a_stage_of_narrow_adds_no_more_runs_than_it_says_and_equal_values_are_one() {
    let (_root, view) = world_of(3 * 1440);
    let mut asked = base(&|q| {
        q["let"] = json!({"mean": "rolling_mean(m.close, n)"});
        q["long"] = json!({"entry": "m.close < mean", "stop_loss": "width", "max_bars": 30});
    });
    asked["kind"] = json!("fx_trial_vary");
    asked["vary"] = json!([
        {"name": "n", "from": 5, "to": 60, "whole": true},
        {"name": "width", "from": 0.001, "to": 0.01},
    ]);
    asked["sample"] = json!({"runs": 20, "seed": 1});
    // More places than the runs of a stage.
    asked["narrow"] = json!({"by": "mean_return", "runs": 2, "around": 5, "min_trades": 1});
    let varied = qrp_qql::fx_trial_vary::compile(&asked).unwrap();
    let made = varied.runs().unwrap();
    let trials: Vec<_> = made.iter().map(|(_, trial)| trial).collect();
    let mut rows = qrp_qql::fx_trial_vary::Rows::default();
    let mut at = 0;
    briefs(
        &view,
        &trials,
        varied.max_runs,
        varied.by_day(),
        None,
        None,
        &mut |one| {
            rows.add(&varied, &varied.points[at], &one);
            at += 1;
        },
    )
    .unwrap();
    let more = rows.refine(&varied).unwrap();
    assert!(!more.is_empty());
    assert!(more.len() <= 2, "{} runs", more.len());

    // `1` and `1.0` of a grid are the same value.
    let mut grid = asked.clone();
    grid.as_object_mut().unwrap().remove("sample");
    grid.as_object_mut().unwrap().remove("narrow");
    grid["vary"] =
        json!([{"name": "n", "values": [10, 10.0, 20]}, {"name": "width", "values": [0.004]}]);
    let refused = qrp_qql::fx_trial_vary::compile(&grid)
        .err()
        .expect("refused");
    assert!(refused.message.contains("同じ値"), "{}", refused.message);

    // An instant with seconds is refused: the canonical form is to the minute.
    let refused = compile(&base(&|q| q["from"] = json!("2024-02-29T06:00:30")))
        .err()
        .expect("refused");
    assert!(refused.message.contains("from"), "{}", refused.message);
}

/// The trials of a sweep are made a block of its runs at a time: only the first block's are
/// kept from the reading of the query, and the answer is the same however the runs are cut.
#[test]
fn the_runs_of_a_sweep_cut_into_blocks_answer_as_the_runs_at_once() {
    use qrp_qql::fx_trial_vary::{BLOCK, Rows};
    let (_root, view) = world_of(3 * 1440);
    let mut asked = base(&|q| {
        q["let"] = json!({"mean": "rolling_mean(m.close, n)"});
        q["long"] = json!({"entry": "m.close < mean", "stop_loss": "width", "max_bars": 30});
    });
    asked["kind"] = json!("fx_trial_vary");
    asked["vary"] = json!([
        {"name": "n", "from": 5, "to": 60, "whole": true},
        {"name": "width", "from": 0.001, "to": 0.01},
    ]);
    asked["sample"] = json!({"runs": BLOCK + 200, "seed": 1});
    asked["days"] = json!(true);
    let rows_of = |cut: usize| {
        let varied = qrp_qql::fx_trial_vary::compile(&asked).unwrap();
        assert_eq!(varied.points.len(), BLOCK + 200);
        let mut rows = Rows::default();
        for here in varied.points.chunks(cut) {
            let made = varied.block(0, here).unwrap();
            assert_eq!(made.len(), here.len());
            let trials: Vec<_> = made.iter().map(|(_, trial)| trial).collect();
            let mut at = 0;
            briefs(
                &view,
                &trials,
                varied.max_runs,
                varied.by_day(),
                None,
                None,
                &mut |one| {
                    rows.add(&varied, &here[at], &one);
                    at += 1;
                },
            )
            .unwrap();
        }
        rows.answer(&varied).unwrap()
    };
    let at_once = rows_of(BLOCK + 200);
    assert_eq!(at_once["total_runs"], BLOCK + 200);
    assert_eq!(rows_of(BLOCK), at_once);
    assert_eq!(rows_of(7), at_once);
}

/// The calls of a judgement that goes on from the states the one before kept
/// (`calls_resumed_carried`) are those of one that follows every bar, as the live bars grow
/// minute by minute and after the record's last call moves the first bar worked out.
#[test]
fn the_calls_from_the_states_kept_are_the_calls_of_every_bar() {
    let (_root, view) = world_of(600);
    let query = base(&|q| {
        // The period begins 24 bars into the bars held.
        q["from"] = json!("2024-02-29T12:00");
        q["long"] = json!({
            "entry": "m.close > swing_price(m.high, m.low, 2, 2) & wilder_mean(m.high - m.low, 5, start=first) > 0",
            "exit": "m.close < swing_price(m.high, m.low, 2, 1)",
            "max_bars": 6,
        });
        // The line that follows two bands is followed from its state too.
        q["let"] = json!({
            "side": "supertrend_side(rolling_mean(m.high, 3), rolling_mean(m.low, 3), m.close)",
        });
        q["short"] = json!({
            "entry": "side == -1 & lag(side, 1) == 1",
            "exit": "side == 1",
            "max_bars": 6,
        });
    });
    let trial = compile(&query).unwrap();
    let mut carried = qrp_dsl::Carried::new(1 << 20);
    let mut last: Option<Call> = None;
    let (mut found, mut shorts) = (0, 0);
    for end in (600..2 * 1440).step_by(23) {
        let own = minute_bars(600..end);
        let tails = Tails {
            own: &own,
            ..Tails::default()
        };
        let every = calls_resumed_timed(&view, &trial, &tails, last.as_ref())
            .unwrap()
            .0;
        let kept = qrp_qql::fx_trial::calls_resumed_carried(
            &view,
            &trial,
            &tails,
            last.as_ref(),
            Some(&mut carried),
        )
        .unwrap()
        .0;
        assert_eq!(kept, every, "{end} minutes");
        shorts += every.calls.iter().filter(|c| c.side == "short").count();
        // Go on from a call once it is filled, as the record does.
        if let Some(call) = every.calls.iter().rfind(|call| call.filled.is_some()) {
            found += 1;
            last = Some(call.clone());
        }
    }
    assert!(found > 0, "the rules call");
    assert!(shorts > 0, "the line turns down");
    assert!(carried.bytes() > 0, "states are kept");
}

/// A trial whose expressions read only the last bars is worked out a chunk of bars at a
/// time, and what the chunks cannot tell over every bar at once: the result and the calls
/// are the same whatever the chunk, to the last bit of every number.
#[test]
fn a_trial_worked_out_in_chunks_is_the_trial_worked_out_at_once() {
    let (_root, view) = world();
    let m1 = |change: &dyn Fn(&mut Value)| {
        base(&|q| {
            q["frame"] = json!("m1");
            q["from"] = json!("2024-02-29T08:00");
            change(q);
        })
    };
    let cross = |q: &mut Value| {
        q["let"] = json!({
            "fast": "rolling_mean(m.close, 5)",
            "slow": "rolling_mean(m.close, 30)",
            "range": "rolling_max(m.high, 20) - rolling_min(m.low, 20)",
        });
        q["long"] =
            json!({"entry": "fast > slow & lag(fast, 1) <= lag(slow, 1)", "exit": "fast < slow"});
        q["short"] =
            json!({"entry": "fast < slow & lag(fast, 1) >= lag(slow, 1)", "exit": "fast > slow"});
    };
    let queries = [
        // The cross of two means, always in the market.
        m1(&cross),
        // Levels read from columns, a moved stop, hours and the table of the trades.
        m1(&|q| {
            cross(q);
            q["long"]["stop_loss"] = json!("range / m.close");
            q["long"]["take_profit"] = json!(0.0004);
            q["long"]["stop_trail"] = json!("range / m.close / 2");
            q["short"]["stop_loss"] = json!(0.002);
            q["short"]["stop_loss_close"] = json!(0.0003);
            q["short"]["max_bars"] = json!(45);
            q["hours"] = json!({"entry_jst": [["09:00", "23:00"]], "flat_jst": "05:00"});
            q["horizons"] = json!([5, 60]);
            q["trade_stats"] = json!({
                "group_by": ["side", "reason"],
                "agg": {"pips": "sum(pips)", "wide": "mean(range)"},
                "columns": {"range": "range"},
            });
        }),
        // An entry by a limit order.
        m1(&|q| {
            cross(q);
            q["long"]["entry_limit"] = json!({"from": "bid", "offset": 0.00002, "bars": 3});
        }),
        // A period that begins fewer bars after the first than the expressions read back.
        m1(&|q| {
            cross(q);
            q["from"] = json!("2024-02-29T06:10");
        }),
        // What reads every bar since a start, and a longer frame: not told in chunks.
        m1(&|q| {
            q["long"] = json!({"entry": "m.close > ema(m.close, 20, start=first) & lag(m.close, 1) <= lag(ema(m.close, 20, start=first), 1)", "max_bars": 10});
        }),
        m1(&|q| {
            q["long"] = json!({"entry": "m.close > m15.close & lag(m.close, 1) <= m15.close", "max_bars": 10});
        }),
        // An unknown input of a function of the last bars (the logarithm of a fall).
        m1(&|q| {
            q["long"] = json!({"entry": "rolling_mean(log(pct_change(m.close, 1)), 3) > -9", "max_bars": 10});
        }),
    ];
    // `held_mb` is the estimate of what the run holds, which the chunks make smaller.
    let result = |compiled: &qrp_qql::fx_trial::FxTrial| {
        let mut result = run(&view, compiled).map_err(|e| e.code)?;
        result.as_object_mut().unwrap().remove("held_mb");
        Ok::<Value, &'static str>(result)
    };
    let called = |compiled: &qrp_qql::fx_trial::FxTrial| {
        calls(&view, compiled)
            .map(|found| found.calls)
            .map_err(|e| e.code)
    };
    let mut trades = 0;
    for query in &queries {
        let compiled = compile(query).unwrap_or_else(|e| panic!("{}: {query}", e.message));
        let at_once = qrp_qql::fx_search::with_chunk_bars(usize::MAX, || {
            (result(&compiled), called(&compiled))
        });
        let rows = at_once
            .0
            .as_ref()
            .unwrap_or_else(|code| panic!("{code}: {query}"));
        trades += rows["total_rows"].as_u64().unwrap();
        for chunk in [1, 7, 64, 1000, 2879] {
            let in_chunks = qrp_qql::fx_search::with_chunk_bars(chunk, || {
                (result(&compiled), called(&compiled))
            });
            // (Not `assert_eq`: a result is long.)
            assert!(in_chunks == at_once, "chunks of {chunk}: {query}");
        }
    }
    // The trials trade: equal results are not empty ones.
    assert!(trades > 20, "{trades}");
}

/// A `let` written `carry 式 from 初めの式` is a row carried from bar to bar: its readers
/// read it by name, and the trial is the trial of the same rule written without it.
#[test]
fn a_let_that_is_a_carry_row_is_followed_bar_by_bar() {
    let (_root, view) = world();
    let trial = |lets: Value, entry: &str| {
        let query = base(&|q| {
            q["let"] = lets.clone();
            q["long"] = json!({"entry": entry, "max_bars": 2});
        });
        let mut result = run(&view, &compile(&query).unwrap()).unwrap();
        // What differs is the query's own text.
        for key in ["query", "query_id", "id", "elapsed_ms"] {
            result.as_object_mut().unwrap().remove(key);
        }
        result
    };
    // The third bar in a row that closed over its open, counted by a row and written out.
    let carried = trial(
        json!({
            "up": "m.close > m.open",
            "n": "carry if(up, prev.n + 1, 0) from 0",
        }),
        "n == 3 & is_known(lag(m.close, 3))",
    );
    let written = trial(
        json!({"up": "m.close > m.open"}),
        "up & lag(up, 1) & lag(up, 2) & !lag(up, 3)",
    );
    assert!(carried["total_rows"].as_u64().unwrap() > 0);
    assert_eq!(carried["rows"], written["rows"]);
    assert_eq!(carried["summary"], written["summary"]);
    // Rows that read each other: a level that only rises while the side is up, and the side.
    let query = base(&|q| {
        q["let"] = json!({
            "floor": "carry if(prev.side == 1, max(m.low - 0.05, prev.floor), m.low - 0.05) from m.low - 0.05",
            "side": "carry if(m.close < floor, -1, if(m.close > prev.floor + 0.1, 1, prev.side)) from 1",
        });
        q["long"] = json!({"entry": "side == 1 & lag(side, 1) == -1", "exit": "side == -1", "max_bars": 40});
    });
    let result = run(&view, &compile(&query).unwrap()).unwrap();
    assert!(result["total_rows"].as_u64().unwrap() > 0);
    // What rows cannot say is refused with the reason.
    let refused = |lets: Value| {
        let query = base(&|q| {
            q["let"] = lets.clone();
            q["long"] = json!({"entry": "a > 0", "max_bars": 2});
        });
        match compile(&query) {
            Ok(_) => panic!("{lets}: not refused"),
            Err(refusal) => refusal.code,
        }
    };
    assert_eq!(
        refused(json!({"a": "carry b + 1 from 0", "b": "carry a + 1 from 0"})),
        "QQL_LET_CYCLE"
    );
    assert_eq!(
        refused(json!({"a": "carry rolling_mean(prev.a, 3) + m.close from m.close"})),
        "DSL_CARRY_HISTORY"
    );
    assert_eq!(
        refused(json!({"a": "carry prev.a + 1 from b", "b": "carry m.close from m.close"})),
        "DSL_CARRY_FROM"
    );
}

/// Runs that differ in a number of a `carry` row, run together, are the runs run alone: no
/// row of one run is read by another. And a script's `carry` lines are the `let`s of its
/// trial.
#[test]
fn carried_rows_of_runs_together_are_each_runs_own() {
    let (_root, view) = world();
    let varied = qrp_qql::fx_trial_vary::compile(&base(&|q| {
        q["kind"] = json!("fx_trial_vary");
        q["let"] = json!({
            "n": "carry if(m.close > m.open + step, prev.n + 1, 0) from 0",
            "top": "carry if(n == 0, m.high, max(prev.top, m.high)) from m.high",
        });
        q["long"] = json!({"entry": "n == want", "exit": "m.close < top - 0.02", "max_bars": 6});
        q["vary"] = json!([
            {"name": "step", "values": [0, 0.01, 0.02]},
            {"name": "want", "values": [1, 2, 3]},
        ]);
    }))
    .unwrap();
    let runs = varied.runs().unwrap();
    assert_eq!(runs.len(), 9);
    let trials: Vec<_> = runs.iter().map(|(_, trial)| trial).collect();
    let mut together = Vec::new();
    briefs(
        &view,
        &trials,
        trials.len(),
        false,
        None,
        None,
        &mut |row| together.push(row),
    )
    .unwrap();
    let mut traded = 0;
    for (k, trial) in trials.iter().enumerate() {
        let mut alone = Vec::new();
        briefs(&view, &[*trial], 1, false, None, None, &mut |row| {
            alone.push(row)
        })
        .unwrap();
        assert_eq!(alone[0], together[k], "run {k}");
        let whole = run(&view, trial).unwrap();
        traded += whole["total_rows"].as_u64().unwrap();
    }
    assert!(traded > 0);
    // Not one result nine times.
    assert!(together.iter().any(|row| *row != together[0]));
    // The script's lines.
    let script = qrp_strategy::fx_script::parse(
        "market(fx, asset = gmo.fx.usdjpy.m1, frame = m15)\n$step: 0.01\ncarry n = if(m.close > m.open + $step, prev.n + 1, 0) from 0\ncarry top = if(n == 0, m.high, max(prev.top, m.high)) from m.high\nentry(n == 2)\nexit(m.close < top - 0.02)\nmax_bars(6)",
    )
    .unwrap();
    let mut query = base(&|_| {});
    for (key, value) in script.trial_keys() {
        query[key] = value;
    }
    let of_script = run(&view, &compile(&query).unwrap()).unwrap();
    let written = run(&view, &runs[4].1).unwrap();
    assert_eq!(json!(runs[4].0), json!([0.01, 2]));
    // (A run of a sweep keeps fewer rows; the numbers are of all of them.)
    assert_eq!(of_script["total_rows"], written["total_rows"]);
    assert_eq!(of_script["summary"], written["summary"]);
}

/// `intrabar`: the rules of a long frame are judged at every minute of the bar in the making,
/// an entry is decided once in each bar, and it is filled at the open of the next minute.
#[test]
fn a_rule_judged_in_the_bar_being_made_enters_at_a_minute_once_in_each_bar() {
    let (_root, view) = world();
    let query = |change: &dyn Fn(&mut Value)| {
        base(&|q| {
            q["long"] = json!({"entry": "m.close > m.open + 0.03", "max_bars": 1});
            q["limit"] = json!(2000);
            change(q);
        })
    };
    let whole = run(&view, &compile(&query(&|_| {})).unwrap()).unwrap();
    let made = compile(&query(&|q| q["intrabar"] = json!(true))).unwrap();
    assert_eq!(made.canonical["intrabar"], json!(true));
    assert_eq!(compile(&made.canonical).unwrap().id, made.id);
    assert_ne!(made.id, compile(&query(&|_| {})).unwrap().id);
    let said = run(&view, &made).unwrap();
    assert_eq!(said["intrabar"]["frame"], "m15");
    assert_eq!(said["intrabar"]["minutes_per_bar"], 15);
    // The minutes followed are those of the period (two days here); a shorter period follows
    // fewer.
    assert_eq!(said["intrabar"]["minutes"], 2880);
    let shorter = run(
        &view,
        &compile(&query(&|q| {
            q["intrabar"] = json!(true);
            q["from"] = json!("2024-03-01T06:00");
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(shorter["intrabar"]["minutes"], 1440);
    // The entries decided in a bar that has ended, and those its close would not have decided
    // (here the rule only stays true once it is true).
    assert!(said["intrabar"]["entries_in_ended_bars"].as_u64().unwrap() > 30);
    assert_eq!(said["intrabar"]["entries_not_true_at_the_bars_end"], 0);
    // A rule that can turn false again within the bar has entries the bar's end takes back.
    let turning = run(
        &view,
        &compile(&query(&|q| {
            q["intrabar"] = json!(true);
            q["long"] = json!({"entry": "m.close > m.open", "max_bars": 1});
        }))
        .unwrap(),
    )
    .unwrap();
    let (all, gone) = (
        turning["intrabar"]["entries_in_ended_bars"]
            .as_u64()
            .unwrap(),
        turning["intrabar"]["entries_not_true_at_the_bars_end"]
            .as_u64()
            .unwrap(),
    );
    assert!(all > 30 && gone > 0 && gone < all, "{gone} of {all}");
    let column = |said: &Value, name: &str| -> usize {
        said["columns"]
            .as_array()
            .unwrap()
            .iter()
            .position(|c| c == name)
            .unwrap()
    };
    // The 15-minute bar a time of the rows is in: its date and the quarter of the hour.
    let bar_of = |text: &str| {
        format!(
            "{}{:02}",
            &text[..13],
            text[14..16].parse::<u32>().unwrap() / 15
        )
    };
    let (decided, entry) = (column(&said, "decided_time"), column(&said, "entry_time"));
    let rows = said["rows"].as_array().unwrap();
    assert!(rows.len() > 30, "{}", rows.len());
    let mut bars = std::collections::BTreeSet::new();
    let mut inside = 0;
    for row in rows {
        let (at, filled) = (row[decided].as_str().unwrap(), row[entry].as_str().unwrap());
        // Decided once in a bar; filled at the next minute's open, inside the bar or at its end.
        assert!(bars.insert(bar_of(at)), "two entries in the bar of {at}");
        inside += usize::from(filled[14..16].parse::<u32>().unwrap() % 15 != 0);
    }
    assert!(
        inside > rows.len() / 2,
        "{inside} of {} inside a bar",
        rows.len()
    );
    // Entered before the bar ended, the entries are at the minutes of the bars; at the
    // close of the bars they are all on the bars' edges.
    let whole_rows = whole["rows"].as_array().unwrap();
    assert!(!whole_rows.is_empty());
    for row in whole_rows {
        assert_eq!(
            row[column(&whole, "entry_time")].as_str().unwrap()[14..16]
                .parse::<u32>()
                .unwrap()
                % 15,
            0
        );
    }
    // A later period gives the rows of the same rule that come in it (the bars before it
    // only give the state; a bar entered in is not cut by the period's first minute).
    let later = run(
        &view,
        &compile(&query(&|q| {
            q["intrabar"] = json!(true);
            q["from"] = json!("2024-03-01T06:00");
        }))
        .unwrap(),
    )
    .unwrap();
    let later_rows = later["rows"].as_array().unwrap();
    assert!(!later_rows.is_empty() && later_rows.len() < rows.len());
    for row in later_rows {
        assert!(
            rows.contains(row),
            "a row of the later period is not in the whole period's: {row}"
        );
    }
    // What it is not given for yet is refused.
    for (change, word) in [
        (json!({"frame": "m1"}), "1分足"),
        (json!({"horizons": [3]}), "horizons"),
        (json!({"expected": true}), "expected"),
        (
            json!({"long": {"entry": "h1.close > m.close", "max_bars": 1}}),
            "別の足",
        ),
    ] {
        let error = compile(&query(&|q| {
            q["intrabar"] = json!(true);
            for (key, value) in change.as_object().unwrap() {
                q[key] = value.clone();
            }
        }))
        .err()
        .unwrap();
        assert!(
            error.message.contains("intrabar") && error.message.contains(word),
            "{word}: {}",
            error.message
        );
    }
    // Its calls are told too: entries decided at minutes inside the bars.
    let told = calls(&view, &made).unwrap();
    assert!(
        told.calls
            .iter()
            .any(|c| c.entry && c.decided % (15 * 60_000_000) != 0),
        "{:?}",
        told.calls
    );
}
