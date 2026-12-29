//! `fx_shapes` over a small Data Plane of synthetic 1-minute bars: the points are those the
//! bars up to the end of the period confirm, and the candidates are worked out from them
//! alone.

use qrp_data::{DataPlane, Date, FX_MINUTE_MICROS, FxBar, FxFrame, View};
use qrp_dsl::Swings;
use qrp_qql::fx_shapes::{LiveTail, candidates, compile, run, run_with_tail, run_with_tail_in};
use serde_json::{Value, json};
use tempfile::TempDir;

/// USD/JPY, every minute of 2024-02-28 21:00 UTC (06:00 in Japan) for two days: a slow wave
/// with a faster one on it.
fn world() -> (TempDir, View) {
    let (root, view, _) = world_holding(2 * 1440);
    (root, view)
}

/// [`world`] with only the first `held` minutes in the view; the rest are given beside it.
fn world_holding(held: usize) -> (TempDir, View, Vec<FxBar>) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let first =
        (i64::from(Date::parse("2024-02-28").unwrap().0) * 1440 + 21 * 60) * FX_MINUTE_MICROS;
    let level = |m: i64| {
        let m = m as f64;
        150.0 + (((m / 240.0).sin() + 0.4 * (m / 55.0).sin()) * 500.0).round() / 1000.0
    };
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
    ingest.add_fx_bars("USD_JPY", &bars[..held]).unwrap();
    ingest.publish().unwrap();
    (root, plane.open_view().unwrap(), bars[held..].to_vec())
}

/// The minutes after the view's last, joined, read as a view that holds them: the same points
/// and candidates. The minutes of the tail at or after the end of the period are not read, so
/// whatever they hold the result is the same.
#[test]
fn the_minutes_joined_after_the_views_are_read_as_if_the_view_held_them() {
    let (_whole_root, whole) = world();
    // The view ends inside a bar of 15 minutes: the bar is made of both.
    let (_root, view, tail) = world_holding(1440 + 7);
    let strip = |mut result: Value| {
        let live = result["live"].take();
        result["held"].take();
        (result, live)
    };
    for (to, minutes) in [
        ("2024-03-02T06:00", 1440 - 7),
        ("2024-03-01T19:30", 13 * 60 + 30 - 7),
        ("2024-03-01T06:00", 0),
    ] {
        let query = compile(&query(to)).unwrap();
        let (expected, none) = strip(run(&whole, &query).unwrap());
        assert_eq!(none["minutes"], 0);
        let joined = LiveTail {
            minutes: &tail,
            may_lack_rates: 2,
        };
        let (result, live) = strip(run_with_tail(&view, &query, joined).unwrap());
        assert_eq!(result, expected, "{to}");
        assert_eq!(live["minutes"], minutes, "{to}");
        if minutes > 0 {
            assert_eq!(live["from"], "2024-03-01T06:07+09:00");
            assert_eq!(live["may_lack_rates"], 2);
            assert!(result["points"].as_array().unwrap().len() >= 3);
        }
        // The minutes at or after the end of the period, changed: the same result.
        let end = tail
            .iter()
            .position(|m| m.open_time >= tail[0].open_time + (minutes as i64) * FX_MINUTE_MICROS)
            .unwrap_or(tail.len());
        let mut other = tail.clone();
        for minute in &mut other[end..] {
            minute.bid = minute.bid.map(|v| v + 3.0);
            minute.ask = minute.ask.map(|v| v - 2.0);
        }
        let changed = LiveTail {
            minutes: &other,
            may_lack_rates: 2,
        };
        assert_eq!(
            strip(run_with_tail(&view, &query, changed).unwrap()).0,
            expected
        );
        // Without the tail the view's own minutes are all there is.
        if minutes > 0 {
            assert_ne!(strip(run(&view, &query).unwrap()).0, expected);
        }
    }
}

fn query(to: &str) -> Value {
    json!({
        "kind": "fx_shapes", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
        "from": "2024-02-29T06:00", "to": to, "k": 3,
    })
}

#[test]
fn the_points_and_the_candidates_are_those_of_the_bars_up_to_the_end_of_the_period() {
    let (_root, view) = world();
    let all = view.fx_bars(
        "USD_JPY",
        FxFrame::M15,
        i64::MIN,
        i64::MAX,
        21 * 60 * FX_MINUTE_MICROS,
    );
    // The middle of two decimals is the `f64` nearest to their mean (旧番号 1384; it was
    // `(bid + ask) / 2.0`, which is one ulp off for some, 149.42000000000002 for 149.42).
    let mid = |c: usize| -> Vec<f64> {
        (0..all.len())
            .map(|i| qrp_data::decimal::middle(all.bid[c][i], all.ask[c][i]))
            .collect()
    };
    let (high, low) = (mid(1), mid(2));
    let mut seen = 0;
    // The end of the period at several bars: each result is that of the bars before it.
    for (to, bars) in [
        ("2024-03-02T06:00", 192usize),
        ("2024-03-01T06:00", 96),
        ("2024-02-29T19:30", 54),
    ] {
        let result = run(&view, &compile(&query(to)).unwrap()).unwrap();
        assert_eq!(result["kind"], "fx_shapes");
        assert_eq!(result["bars_evaluated"], bars);
        let mut swings = Swings::new(3, usize::MAX);
        for t in 0..bars {
            swings.step(&high[..bars], &low[..bars], t);
        }
        let points = result["points"].as_array().unwrap();
        assert_eq!(points.len(), swings.points().len());
        assert!(points.len() >= 3, "{to}: {}", points.len());
        for (row, point) in points.iter().zip(swings.points()) {
            assert_eq!(row["price"].as_f64().unwrap(), point.price);
            assert_eq!(row["side"], if point.peak { "peak" } else { "valley" });
            // Confirmed at the end of the third bar after its own, inside the period.
            assert!(point.bar + 3 < bars);
            assert!(row["confirmed_at"].as_str().unwrap() > row["time"].as_str().unwrap());
            assert!(row["confirmed_at"].as_str().unwrap() <= result["at"].as_str().unwrap());
        }
        // The open point is on the other side of the newest point, and not confirmed.
        let open = &result["open"];
        assert_ne!(open["side"], points.last().unwrap()["side"]);
        assert_eq!(open["confirmed_at"], Value::Null);
        assert_eq!(
            open["price"].as_f64(),
            swings.open().map(|(price, _)| price)
        );
        let close = qrp_data::decimal::middle(all.bid[3][bars - 1], all.ask[3][bars - 1]);
        let expected = candidates(swings.points(), swings.open(), bars - 1, close);
        // A candidate whose end line is crossed is left out unless asked for.
        let expected: Vec<_> = expected
            .into_iter()
            .filter(|c| c.stage() != "failed")
            .collect();
        // One row a shape, its other fits after it: flattened, the candidates in order of
        // each shape's first.
        let shapes = result["candidates"].as_array().unwrap();
        let mut names: Vec<&str> = Vec::new();
        for c in &expected {
            if !names.contains(&c.shape) {
                names.push(c.shape);
            }
        }
        assert_eq!(
            shapes
                .iter()
                .map(|r| r["shape"].as_str().unwrap())
                .collect::<Vec<_>>(),
            names
        );
        let mut rows: Vec<&Value> = Vec::new();
        let mut ordered: Vec<&qrp_qql::fx_shapes::Candidate> = Vec::new();
        for shape in shapes {
            rows.push(shape);
            rows.extend(shape["alternatives"].as_array().unwrap());
            ordered.extend(expected.iter().filter(|c| c.shape == shape["shape"]));
        }
        assert_eq!(rows.len(), expected.len());
        for (row, candidate) in rows.into_iter().zip(ordered) {
            assert_eq!(
                row["unit"].as_f64().unwrap(),
                (candidate.b - candidate.a).abs()
            );
            assert_eq!(row["shape"], candidate.shape);
            assert_eq!(row["stage"], candidate.stage());
            assert_eq!(row["evidence"].as_f64().unwrap(), candidate.evidence());
            assert_eq!(row["points_used"], candidate.used);
            assert_eq!(row["provisional"], candidate.provisional);
            assert_eq!(row["score_mean"].as_f64().unwrap(), candidate.mean());
            assert!(row["score_min"].as_f64().unwrap() > 0.0);
            assert_eq!(row["next"].is_null(), candidate.next.is_none());
            let lines = row["lines"].as_array().unwrap();
            assert_eq!(lines.len(), candidate.lines.len());
            for (line, expected) in lines.iter().zip(&candidate.lines) {
                assert_eq!(line["price"].as_f64().unwrap(), expected.price);
                assert_eq!(
                    line["role"],
                    if expected.complete {
                        "complete"
                    } else {
                        "fail"
                    }
                );
                assert_eq!(line["crossed"], expected.crossed);
                assert_eq!(line["through"].is_null(), expected.through.is_none());
            }
        }
        seen += expected.len();
    }
    assert!(seen > 0);
}

#[test]
fn a_query_is_checked_and_written_out() {
    let compiled = compile(&query("2024-03-02T06:00")).unwrap();
    assert_eq!(compiled.canonical["k"], 3);
    assert_eq!(compiled.canonical["day_start"], "06:00");
    let again = compile(&compiled.canonical).unwrap();
    assert_eq!(again.id, compiled.id);
    assert!(qrp_qql::fx::is_fx(&compiled.canonical));
    for bad in [json!(0), json!(501), json!("3"), Value::Null] {
        let mut q = query("2024-03-02T06:00");
        q["k"] = bad;
        assert_eq!(compile(&q).err().unwrap().code, "QQL_INVALID_QUERY");
    }
    assert_eq!(
        (
            &compiled.canonical["min_score"],
            &compiled.canonical["min_points"]
        ),
        (&json!(0.0), &json!(3))
    );
    for (key, bad) in [
        ("min_score", json!(1.5)),
        ("min_points", json!(2)),
        ("min_points", json!(7)),
    ] {
        let mut q = query("2024-03-02T06:00");
        q[key] = bad;
        assert_eq!(compile(&q).err().unwrap().code, "QQL_INVALID_QUERY");
    }
    let mut q = query("2024-03-02T06:00");
    q["limit"] = json!(10);
    assert_eq!(compile(&q).err().unwrap().code, "QQL_INVALID_QUERY");
}

#[test]
fn the_least_score_and_the_least_points_leave_candidates_out() {
    let (_root, view) = world();
    let ask = |change: &dyn Fn(&mut Value)| {
        let mut q = query("2024-03-02T06:00");
        change(&mut q);
        run(&view, &compile(&q).unwrap()).unwrap()
    };
    let flat = |result: &Value| -> Vec<Value> {
        result["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|r| {
                std::iter::once(r.clone()).chain(r["alternatives"].as_array().unwrap().clone())
            })
            .collect()
    };
    let all = flat(&ask(&|_| {}));
    assert!(!all.is_empty());
    let strict = flat(&ask(&|q| {
        q["min_score"] = json!(0.8);
        q["min_points"] = json!(4);
    }));
    let expected = all
        .iter()
        .filter(|r| {
            r["score_min"].as_f64().unwrap() >= 0.8 && r["points_used"].as_u64().unwrap() >= 4
        })
        .count();
    assert_eq!(strict.len(), expected);
    assert!(strict.len() < all.len());
}

#[test]
fn failed_candidates_are_given_when_asked_for_and_the_branches_run_from_the_highest_price() {
    let (_root, view) = world();
    let ask = |to: &str, failed: bool| {
        let mut q = query(to);
        if failed {
            q["include_failed"] = json!(true);
        }
        run(&view, &compile(&q).unwrap()).unwrap()
    };
    let flat = |result: &Value| -> Vec<Value> {
        result["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|r| {
                std::iter::once(r.clone()).chain(r["alternatives"].as_array().unwrap().clone())
            })
            .collect()
    };
    let (mut failed, mut branches) = (0, 0);
    // Every hour of the second day as the end of the period.
    for hour in 6..30 {
        let to = format!("2024-03-0{}T{:02}:00", 1 + hour / 24, hour % 24);
        let (kept, all) = (ask(&to, false), ask(&to, true));
        let (kept_rows, all_rows) = (flat(&kept), flat(&all));
        assert!(kept_rows.iter().all(|r| r["stage"] != "failed"), "{to}");
        let gone = all_rows.iter().filter(|r| r["stage"] == "failed").count();
        assert_eq!(kept_rows.len() + gone, all_rows.len(), "{to}");
        failed += gone;
        // The branches are those of the candidates that have not failed, either way.
        assert_eq!(kept["branches"], all["branches"], "{to}");
        let list = kept["branches"].as_array().unwrap();
        let at = |b: &Value| match b["kind"].as_str().unwrap() {
            "next" => (b["low"].as_f64().unwrap() + b["high"].as_f64().unwrap()) / 2.0,
            _ => b["price"].as_f64().unwrap(),
        };
        assert!(list.windows(2).all(|w| at(&w[0]) >= at(&w[1])), "{to}");
        for branch in list {
            let shapes = branch["shapes"].as_array().unwrap();
            assert!(!shapes.is_empty());
            // Each shape named has a candidate that carries the branch.
            for shape in shapes {
                assert!(kept_rows.iter().any(|r| {
                    r["shape"] == *shape
                        && match branch["kind"].as_str().unwrap() {
                            "next" => {
                                r["next"]["low"] == branch["low"]
                                    && r["next"]["high"] == branch["high"]
                            }
                            _ => r["lines"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .any(|l| l["price"] == branch["price"] && l["crossed"] == false),
                        }
                }));
            }
        }
        branches += list.len();
    }
    assert!(failed > 0 && branches > 0, "{failed} {branches}");
    // The id of a query that does not ask for the failed ones is what it was.
    let plain = compile(&query("2024-03-02T06:00")).unwrap();
    assert!(plain.canonical.get("include_failed").is_none());
    let mut q = query("2024-03-02T06:00");
    q["include_failed"] = json!(false);
    assert_eq!(compile(&q).unwrap().id, plain.id);
    q["include_failed"] = json!("yes");
    assert_eq!(compile(&q).err().unwrap().code, "QQL_INVALID_QUERY");
}

/// With `k_wide` the result carries the stretches the wider points fall into; without it the
/// query and its answer are what they were.
#[test]
fn the_stretches_of_the_wider_points_are_given_when_asked_for() {
    let (_root, view) = world();
    let plain = compile(&query("2024-03-02T06:00")).unwrap();
    assert!(plain.canonical.get("k_wide").is_none());
    assert!(run(&view, &plain).unwrap().get("wide").is_none());
    let asked = |to: &str| {
        let mut q = query(to);
        q["frame"] = json!("m5");
        q["from"] = json!("2024-02-28T06:00");
        q["k_wide"] = json!(6);
        q
    };
    let compiled = compile(&asked("2024-03-02T06:00")).unwrap();
    assert_ne!(compiled.id, plain.id);
    assert_eq!(
        (
            &compiled.canonical["k_wide"],
            &compiled.canonical["same_within"]
        ),
        (&json!(6), &json!(0.1))
    );
    assert_eq!(compile(&compiled.canonical).unwrap().id, compiled.id);
    let result = run(&view, &compiled).unwrap();
    let wide = &result["wide"];
    assert_eq!(
        (&wide["k"], &wide["segments_truncated"]),
        (&json!(6), &json!(false))
    );
    let segments = wide["segments"].as_array().unwrap();
    assert!(segments.len() >= 3, "{segments:?}");
    // Each begins where the one before ends, and only the last is open.
    for pair in segments.windows(2) {
        assert_eq!(pair[0]["to"], pair[1]["from"]);
        assert_eq!(pair[0]["end_price"], pair[1]["start_price"]);
        assert_eq!(pair[0]["open"], false);
    }
    assert_eq!(segments.last().unwrap()["open"], true);
    // The slow wave rises and falls: both runs are there, and what a run says of its
    // points is what it is.
    for (run, said) in [("up", "higher"), ("down", "lower")] {
        let of: Vec<&Value> = segments.iter().filter(|s| s["run"] == run).collect();
        assert!(!of.is_empty(), "{run}");
        for s in of {
            assert_eq!((&s["peaks"], &s["valleys"]), (&json!(said), &json!(said)));
            let net = s["net_pips"].as_f64().unwrap();
            assert_eq!(net > 0.0, run == "up");
            let path = s["path_pips"].as_f64().unwrap();
            assert!(net.abs() <= path + 1e-9 && path > 0.0);
            assert!(s["band_pips"].as_f64().unwrap() >= net.abs() - 1e-9);
        }
    }
    // Nothing after the end of the period is read: the stretches of an earlier end, but its
    // last two (the newest point may still be replaced), are the first of the later end's.
    let earlier = run(&view, &compile(&asked("2024-03-01T12:00")).unwrap()).unwrap();
    let before = earlier["wide"]["segments"].as_array().unwrap();
    assert!(before.len() >= 3);
    let firm = before.len() - 2;
    assert_eq!(&segments[..firm], &before[..firm]);
    // `from` only leaves the stretches that ended before it out.
    let mut later = asked("2024-03-02T06:00");
    later["from"] = json!("2024-03-01T06:00");
    let fewer = run(&view, &compile(&later).unwrap()).unwrap();
    let fewer = fewer["wide"]["segments"].as_array().unwrap();
    assert!(!fewer.is_empty() && fewer.len() < segments.len());
    assert_eq!(fewer[..], segments[segments.len() - fewer.len()..]);
    for (key, bad) in [
        ("k_wide", json!(2)),
        ("k_wide", json!(501)),
        ("k_wide", json!("6")),
        ("same_within", json!(1.5)),
    ] {
        let mut q = asked("2024-03-02T06:00");
        q[key] = bad;
        assert_eq!(compile(&q).err().unwrap().code, "QQL_INVALID_QUERY");
    }
    // What counts as the same height is said with the wider points only.
    let mut q = query("2024-03-02T06:00");
    q["same_within"] = json!(0.2);
    assert_eq!(compile(&q).err().unwrap().code, "QQL_INVALID_QUERY");
}

/// The bars are read a window at a time and only the times and the middle highs and lows are
/// kept: the answer is the same, whatever the size of the window, the frame, the day's
/// beginning, and with the minutes joined after the view's own.
#[test]
fn the_answer_does_not_depend_on_how_many_bars_are_read_at_a_time() {
    let (_root, view, tail) = world_holding(1440 + 7);
    let joined = LiveTail {
        minutes: &tail,
        may_lack_rates: 2,
    };
    for (frame, day_start, to) in [
        ("m1", "06:00", "2024-03-02T05:00"),
        ("m5", "06:00", "2024-03-01T19:30"),
        ("m15", "07:00", "2024-03-02T06:00"),
        ("h1", "06:00", "2024-03-02T06:00"),
        ("h4", "09:30", "2024-03-01T12:00"),
        ("d1", "06:00", "2024-03-02T06:00"),
    ] {
        let query = compile(&json!({
            "kind": "fx_shapes", "asset": "gmo.fx.usdjpy.m1", "frame": frame,
            "from": "2024-02-29T06:00", "to": to, "k": 2, "day_start": day_start,
        }))
        .unwrap();
        let expected = run_with_tail_in(&view, &query, joined, i64::MAX / 4_000_000_000).unwrap();
        assert_eq!(run_with_tail(&view, &query, joined).unwrap(), expected);
        for window in [1, 2, 3, 7, 100, 4096] {
            assert_eq!(
                run_with_tail_in(&view, &query, joined, window).unwrap(),
                expected,
                "{frame} {day_start} {to} window {window}"
            );
        }
    }
}

/// Over a long period of 1-minute bars the wider stretches are tens of thousands; the answer
/// carries the newest 200 of those that end inside the period (and says it cut), the last of
/// them the open one. (Only those are written out: a row of every stretch held at once was
/// most of the memory the answer used.)
#[test]
fn only_the_newest_stretches_inside_the_period_are_written_out() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let first =
        (i64::from(Date::parse("2024-02-28").unwrap().0) * 1440 + 21 * 60) * FX_MINUTE_MICROS;
    let (mut seed, mut price) = (99_u64, 150.0_f64);
    let bars: Vec<FxBar> = (0..20 * 1440)
        .map(|m| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let open = price;
            price += ((seed >> 33) as f64 / (1_u64 << 31) as f64 - 0.5) * 0.05;
            let (high, low) = (open.max(price) + 0.003, open.min(price) - 0.003);
            FxBar {
                open_time: first + m * FX_MINUTE_MICROS,
                bid: [open, high, low, price],
                ask: [open + 0.004, high + 0.004, low + 0.004, price + 0.004],
            }
        })
        .collect();
    let mut ingest = plane.ingest().unwrap();
    ingest.add_fx_bars("USD_JPY", &bars).unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    let wide = |from: &str| {
        let query = compile(&json!({
            "kind": "fx_shapes", "asset": "gmo.fx.usdjpy.m1", "frame": "m1", "from": from,
            "to": "2024-03-17T05:00", "k": 2, "k_wide": 2,
        }))
        .unwrap();
        run(&view, &query).unwrap()["wide"].clone()
    };
    let early = wide("2024-02-28T06:00");
    assert_eq!(early["segments_truncated"], json!(true));
    let shown = early["segments"].as_array().unwrap();
    assert_eq!(shown.len(), 200);
    assert_eq!(shown.last().unwrap()["open"], json!(true));
    // In time order, each beginning after the one before's beginning.
    assert!(
        shown
            .windows(2)
            .all(|pair| pair[0]["from"].as_str() < pair[1]["from"].as_str())
    );
    // A later beginning of the period leaves out the stretches that ended before it.
    let late = wide("2024-03-16T04:00");
    assert_eq!(late["segments_truncated"], json!(false));
    let kept = late["segments"].as_array().unwrap();
    assert!(!kept.is_empty() && kept.len() < 200);
    assert_eq!(kept.last().unwrap(), shown.last().unwrap());
    assert_eq!(late["points"], early["points"]);
}
