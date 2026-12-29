//! `search` over small Data Planes built through `qrp-data` ingestion: the values are
//! those of the Preview evaluator, the measures are the forward returns computed here from
//! the ingested rows, the aggregations agree with the detail rows, look-ahead is refused,
//! and the result does not depend on how the evaluation splits the period into windows.

use std::collections::BTreeMap;

use qrp_data::{DataPlane, Date, View};
use qrp_dsl::{Mode, Program, Request, Settings, Targets, evaluate};
use qrp_qql::History;
use serde_json::{Value, json};
use tempfile::TempDir;

/// A search with no saved Features to call.
fn compile(query: &serde_json::Value) -> Result<qrp_qql::Search, qrp_qql::QqlError> {
    qrp_qql::compile(query, &qrp_dsl::expand::NoFeatures)
}

const CODES: [&str; 6] = ["13010", "13020", "13030", "13040", "13050", "13060"];

fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

/// The unadjusted high of instrument `k` on session `t`: above both the open and the close
/// (by 0..1.2%), so that a measure reading another price than the high does not match it.
fn high_of(open: f64, close: f64, k: usize, t: usize) -> f64 {
    if HIGH_TIE.1.contains(&t) && k == HIGH_TIE.0 {
        return 1000.0;
    }
    open.max(close) * (1.0 + 0.002 * ((t * 3 + k) % 7) as f64)
}

/// Instrument 4 has the same high, above its other prices, on sessions 20 and 22.
const HIGH_TIE: (usize, [usize; 2]) = (4, [20, 22]);

/// Instrument 3 has a close but no high on session 40: the Data Plane keeps no price row
/// for it, as for a day without a trade (docs/spec/data.md: OHLC partly NULL).
const HIGH_NULL: (usize, usize) = (3, 40);
/// Instrument 1 has no trade (no prices) on session 60.
const NO_TRADE: (usize, usize) = (1, 60);
/// Instrument 0 is delisted from session 70 in the world of the `fwd_max_return` test.
const DELISTED: (usize, usize) = (0, 70);

/// A deterministic price path per instrument.
fn close_of(k: usize, t: usize) -> f64 {
    let x = (t as f64 * (0.37 + k as f64 * 0.11)).sin() * 8.0 + (t * (k + 1)) as f64 * 0.05;
    100.0 * (k + 1) as f64 + x
}

struct World {
    _root: TempDir,
    view: View,
    sessions: Vec<Date>,
    /// Per instrument and session: the unadjusted (open, close) and the factor, `None`
    /// without a row.
    rows: Vec<Vec<Option<(f64, f64, f64)>>>,
}

/// Weekdays 2024-01-01..=2024-04-30. Instrument 2 has no row on sessions 30..=32 and a
/// 1:2 split on session 50; instrument 4 is not classified before session 10; instrument 5
/// costs more than the budget.
fn world() -> World {
    world_with(None)
}

/// [`world`], with instrument `k` delisted from session `t` (no price rows from there; a
/// source row with OHLC NULL on session `t + 5`) when `delisted` is `Some((k, t))`.
fn world_with(delisted: Option<(usize, usize)>) -> World {
    world_built(delisted, |k, _| {
        Some(if k % 2 == 0 { "0050" } else { "0100" })
    })
}

/// [`world_with`], with instrument `k`'s 33-sector code on session `t` given by
/// `sector(k, t)` (`None`: the classification row has none).
fn world_built(
    delisted: Option<(usize, usize)>,
    sector: fn(usize, usize) -> Option<&'static str>,
) -> World {
    world_full(delisted, sector, &[])
}

/// [`world_built`], with a source row without prices (like [`NO_TRADE`]'s) for instrument `k` on
/// session `t` carrying the adjustment factor `f` for each `(k, t, f)` of `price_less`.
fn world_full(
    delisted: Option<(usize, usize)>,
    sector: fn(usize, usize) -> Option<&'static str>,
    price_less: &[(usize, usize, f64)],
) -> World {
    let mut calendar = Vec::new();
    let mut d = day("2024-01-01");
    while d <= day("2024-04-30") {
        calendar.push((d, u8::from((d.0 + 3).rem_euclid(7) < 5)));
        d = d.next();
    }
    let sessions: Vec<Date> = calendar
        .iter()
        .filter(|(_, s)| *s == 1)
        .map(|(d, _)| *d)
        .collect();
    let mut bars = Vec::new();
    let mut master = Vec::new();
    let mut rows = vec![vec![None; sessions.len()]; CODES.len()];
    for (k, code) in CODES.iter().enumerate() {
        for (t, date) in sessions.iter().enumerate() {
            if delisted.is_some_and(|(j, s)| k == j && t >= s) {
                // After the delisting, one source row without prices (no price row).
                if delisted.is_some_and(|(_, s)| t == s + 5) {
                    bars.push(json!({
                        "Date": date.to_string(), "Code": code,
                        "O": null, "H": null, "L": null, "C": null, "Vo": 0.0, "AdjFactor": 1.0,
                    }));
                }
                continue;
            }
            if k == 2 && (30..=32).contains(&t) {
                continue;
            }
            let mut close = close_of(k, t);
            let factor = if k == 2 && t == 50 {
                0.5
            } else if let Some((_, _, f)) = price_less.iter().find(|p| (p.0, p.1) == (k, t)) {
                *f
            } else {
                1.0
            };
            if k == 2 && t >= 50 {
                close /= 2.0;
            }
            if k == 5 {
                close *= 1000.0;
            }
            let open = close * (1.0 + 0.003 * ((t + k) % 5) as f64 - 0.006);
            if (k, t) == NO_TRADE || price_less.iter().any(|p| (p.0, p.1) == (k, t)) {
                bars.push(json!({
                    "Date": date.to_string(), "Code": code,
                    "O": null, "H": null, "L": null, "C": null, "Vo": 0.0, "AdjFactor": factor,
                }));
            } else {
                if (k, t) != HIGH_NULL {
                    rows[k][t] = Some((open, close, factor));
                }
                let high = ((k, t) != HIGH_NULL).then(|| high_of(open, close, k, t));
                bars.push(json!({
                    "Date": date.to_string(), "Code": code,
                    "O": open, "H": high, "L": open.min(close), "C": close,
                    "Vo": 1000.0, "AdjFactor": factor,
                }));
            }
            if !(k == 4 && t < 10) {
                master.push(json!({
                    "Date": date.to_string(), "Code": code, "CoName": "x",
                    "S33": sector(k, t), "S33Nm": "x",
                    "Mkt": "0111", "ProdCat": "011",
                }));
            }
        }
    }
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let rows_json: Vec<Value> = calendar
        .iter()
        .map(|(d, s)| json!({"Date": d.to_string(), "HolDiv": s.to_string()}))
        .collect();
    ingest
        .add_calendar(
            json!({ "data": rows_json }).to_string().as_bytes(),
            calendar[0].0,
            calendar[calendar.len() - 1].0,
        )
        .unwrap();
    ingest
        .add_daily_bars(json!({ "data": bars }).to_string().as_bytes())
        .unwrap();
    ingest
        .add_master(json!({ "data": master }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    World {
        _root: root,
        view,
        sessions,
        rows,
    }
}

fn id(code: &str) -> String {
    qrp_data::instrument_id(code).unwrap()
}

/// The values of a Feature source for every instrument over `from..=to`, by instrument id.
fn feature_values(view: &View, source: &str, from: Date, to: Date) -> BTreeMap<String, Vec<f64>> {
    let program = Program::compile(source, Mode::Feature, &[]).unwrap();
    let mut out: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let ids: Vec<String> = CODES.iter().map(|c| id(c)).collect();
    evaluate(
        &program,
        view,
        &Request {
            from,
            to,
            targets: Targets::Instruments(ids),
            primary_admission: true,
        },
        |lane| {
            out.entry(lane.target.to_owned())
                .or_default()
                .extend_from_slice(lane.values);
        },
    )
    .unwrap();
    out
}

/// The forward return of instrument `k` decided on session `t`: the adjusted close of
/// `t + h` over the adjusted open of `t + 1`, from the ingested rows.
fn forward(world: &World, k: usize, t: usize, h: usize) -> Option<f64> {
    let rows = &world.rows[k];
    let cumulative = |s: usize| -> f64 {
        rows[..=s]
            .iter()
            .map(|r| r.map_or(1.0, |(_, _, f)| f))
            .product()
    };
    let (open, _, _) = (*rows.get(t + 1)?)?;
    let (_, close, _) = (*rows.get(t + h)?)?;
    Some((close / cumulative(t + h)) / (open / cumulative(t + 1)) - 1.0)
}

fn query(extra: Value) -> Value {
    let mut q = json!({
        "kind": "search",
        "period": {"from": "2024-01-15", "to": "2024-04-30"},
        "let": {"prox": "s.adj_close / rolling_max(s.adj_close, 5)"},
        "measure": {"r": "fwd_return(3)"},
        "limit": 1000,
    });
    for (k, v) in extra.as_object().unwrap() {
        q[k] = v.clone();
    }
    q
}

/// A detail query: no measure (measures are read only through `agg`).
fn detail_query(extra: Value) -> Value {
    let mut q = query(extra);
    q.as_object_mut().unwrap().remove("measure");
    q
}

/// One group per day and instrument with `prox` and `r` (the rows of a detail with the
/// forward return, read through `agg`): columns `date`, `code`, `prox`, `r`.
fn per_row(extra: Value) -> Value {
    let mut q = query(json!({
        "group_by": ["date", "code"],
        "agg": {"prox": "mean(prox)", "r": "mean(r)"},
    }));
    for (k, v) in extra.as_object().unwrap() {
        q[k] = v.clone();
    }
    q
}

fn session_index(world: &World, date: &str) -> usize {
    world.sessions.binary_search(&day(date)).unwrap()
}

#[test]
fn detail_rows_are_the_evaluator_values_and_the_forward_returns() {
    let mut w = world();
    let search = compile(&per_row(json!({"where": "prox >= 0.97"}))).unwrap();
    let out = run(&mut w.view, None, &search).unwrap();
    assert_eq!(out.columns, vec!["date", "code", "prox", "r"]);
    let prox = feature_values(
        &w.view,
        "input primary s: equity_bar\ns.adj_close / rolling_max(s.adj_close, 5)",
        day("2024-01-15"),
        day("2024-04-30"),
    );
    let first = session_index(&w, "2024-01-15");
    let mut expected = 0;
    for t in first..w.sessions.len() {
        for code in CODES {
            let p = prox[&id(code)][t - first];
            if p.is_finite() && p >= 0.97 {
                expected += 1;
            }
        }
    }
    assert!(expected > 50, "{expected}");
    assert_eq!(out.total_rows, expected);
    assert_eq!(out.rows.len(), expected as usize);
    assert!(!out.truncated);
    for row in &out.rows {
        let t = session_index(&w, row[0].as_str().unwrap());
        let k = CODES.iter().position(|c| id(c) == row[1]).unwrap();
        let p = prox[&id(CODES[k])][t - first];
        assert_eq!(row[2].as_f64().unwrap(), p);
        match forward(&w, k, t, 3) {
            Some(r) => assert!((row[3].as_f64().unwrap() - r).abs() < 1e-12, "{row:?} {r}"),
            None => assert!(row[3].is_null(), "{row:?}"),
        }
    }
    // Instrument 4 is outside the universe before session 10 (not in the period), and
    // the last 3 sessions have no forward return.
    let last = out.rows.last().unwrap();
    assert_eq!(last[0], json!("2024-04-30"));
    assert!(last[3].is_null());
    // The split day's forward return is the adjusted one.
    let t = 48;
    assert!(forward(&w, 2, t, 3).unwrap().abs() < 0.2);
}

/// The highest adjusted high of instrument `k` over sessions `t + 1..=t + h` over the
/// adjusted open of `t + 1`, from the ingested rows (the sessions without a row are
/// skipped); `None` without a row on `t + 1` or `t + h`.
fn forward_max(world: &World, k: usize, t: usize, h: usize) -> Option<f64> {
    let rows = &world.rows[k];
    if t + h >= rows.len() {
        return None;
    }
    let cumulative = |s: usize| -> f64 {
        rows[..=s]
            .iter()
            .map(|r| r.map_or(1.0, |(_, _, f)| f))
            .product()
    };
    let (open, _, _) = rows[t + 1]?;
    // Unknown when the instrument has no price row from session t + h on (delisted).
    rows[t + h..].iter().any(Option::is_some).then_some(())?;
    let high = (t + 1..=t + h)
        .filter_map(|s| rows[s].map(|(o, c, _)| high_of(o, c, k, s) / cumulative(s)))
        .fold(f64::NEG_INFINITY, f64::max);
    Some(high / (open / cumulative(t + 1)) - 1.0)
}

/// `fwd_max_return(h, skip)` and `fwd_days_to_max(h)` by hand: the highest adjusted high
/// of sessions t + 1 + skip..=t + h over the adjusted open of t + 1, and the session (1..=h)
/// of the highest of t + 1..=t + h, the first when it repeats.
fn forward_max_from(
    world: &World,
    k: usize,
    t: usize,
    h: usize,
    skip: usize,
) -> Option<(f64, usize)> {
    forward_max(world, k, t, h)?;
    let rows = &world.rows[k];
    let cumulative = |s: usize| -> f64 {
        rows[..=s]
            .iter()
            .map(|r| r.map_or(1.0, |(_, _, f)| f))
            .product()
    };
    let (open, _, _) = rows[t + 1]?;
    let highs: Vec<(usize, f64)> = (t + 1..=t + h)
        .filter_map(|s| rows[s].map(|(o, c, _)| (s - t, high_of(o, c, k, s) / cumulative(s))))
        .collect();
    let best = |from: usize| {
        highs
            .iter()
            .filter(|(d, _)| *d > from)
            .fold(
                (f64::NEG_INFINITY, 0),
                |b, &(d, v)| if v > b.0 { (v, d) } else { b },
            )
    };
    let (high, _) = best(skip);
    let (_, at) = best(0);
    let r = high / (open / cumulative(t + 1)) - 1.0;
    r.is_finite().then_some((r, at))
}

#[test]
fn forward_max_after_skipped_sessions_and_the_session_of_the_highest() {
    let mut w = world_with(Some(DELISTED));
    let search = compile(&query(json!({
        "measure": {"m7": "fwd_max_return(7)", "m72": "fwd_max_return(7, 2)",
                    "m56": "fwd_max_return(5, 4)", "d7": "fwd_days_to_max(7)"},
        "group_by": ["date", "code"],
        "agg": {"m7": "mean(m7)", "m72": "mean(m72)", "m56": "mean(m56)", "d7": "mean(d7)"},
    })))
    .unwrap();
    let out = run(&mut w.view, None, &search).unwrap();
    let col = |name: &str| out.columns.iter().position(|c| c == name).unwrap();
    let (m7, m72, m56, d7) = (col("m7"), col("m72"), col("m56"), col("d7"));
    let (mut known, mut late) = (0, 0);
    for row in &out.rows {
        let t = session_index(&w, row[0].as_str().unwrap());
        let k = CODES.iter().position(|c| id(c) == row[1]).unwrap();
        for (c, h, skip) in [(m7, 7, 0), (m72, 7, 2), (m56, 5, 4)] {
            match forward_max_from(&w, k, t, h, skip) {
                Some((m, _)) => {
                    let v = row[c].as_f64().unwrap();
                    assert!((v - m).abs() < 1e-12, "{row:?} {h} {skip} {m}");
                    known += 1;
                }
                None => assert!(row[c].is_null(), "{row:?} {h} {skip}"),
            }
        }
        match forward_max_from(&w, k, t, 7, 0) {
            Some((_, at)) => {
                assert_eq!(row[d7].as_f64(), Some(at as f64), "{row:?}");
                late += usize::from(at > 2);
            }
            None => assert!(row[d7].is_null(), "{row:?}"),
        }
        // After skipping, the high is at most the whole window's.
        if let (Some(all), Some(after)) = (row[m7].as_f64(), row[m72].as_f64()) {
            assert!(after <= all + 1e-12, "{row:?}");
        }
    }
    assert!(known > 1000 && late > 100, "{known} {late}");
    for bad in [
        "fwd_max_return(5, 5)",
        "fwd_max_return(5, 1.5)",
        "fwd_days_to_max(5, 1)",
    ] {
        let err = compile(&query(json!({
            "measure": {"m": bad}, "group_by": ["year(date)"], "agg": {"m": "mean(m)"},
        })))
        .err()
        .unwrap();
        assert_eq!(err.code, "QQL_INVALID_EXPRESSION", "{bad}");
    }
    // The same high twice: the first session of it, and the same high after skipping it.
    let cell = |t: usize, k: usize, c: usize| {
        let date = json!(w.sessions[t].to_string());
        out.rows
            .iter()
            .find(|r| r[0] == date && r[1] == json!(id(CODES[k])))
            .map(|r| r[c].clone())
            .unwrap()
    };
    let (tie, [first, _]) = HIGH_TIE;
    assert_eq!(cell(first - 2, tie, d7), json!(2.0));
    assert_eq!(cell(first - 2, tie, m7), cell(first - 2, tie, m72));
    // Instrument 2 has no row on sessions 30..=32: after skipping session 29, nothing is
    // left of t+2..=t+4, while the whole window has session 29's high.
    let gap = compile(&query(json!({
        "measure": {"m4": "fwd_max_return(4)", "m41": "fwd_max_return(4, 1)"},
        "group_by": ["date", "code"],
        "agg": {"m4": "mean(m4)", "m41": "mean(m41)"},
    })))
    .unwrap();
    let gap = run(&mut w.view, None, &gap).unwrap();
    let date = json!(w.sessions[28].to_string());
    let row = gap
        .rows
        .iter()
        .find(|r| r[0] == date && r[1] == json!(id(CODES[2])))
        .unwrap();
    assert!(row[2].is_f64() && row[3].is_null(), "{row:?}");
    // Refused outside `agg` like the other measures.
    for extra in [
        json!({"let": {"x": "fwd_days_to_max(5)"}}),
        json!({"where": "fwd_days_to_max(5) > 1"}),
        json!({"let": {"x": "fwd_max_return(5, 1)"}}),
        json!({"where": "fwd_max_return(5, 1) > 1"}),
    ] {
        assert_eq!(compile(&query(extra)).err().unwrap().code, "QQL_LOOKAHEAD");
    }
    w.view.set_window_bytes(1);
    assert_eq!(run(&mut w.view, None, &search).unwrap(), out);
}

#[test]
fn forward_max_is_the_highest_adjusted_high_over_the_next_open() {
    let mut w = world_with(Some(DELISTED));
    let search = compile(&query(json!({
        "measure": {"m3": "fwd_max_return(3)", "m7": "fwd_max_return(7)", "r": "fwd_return(3)"},
        "group_by": ["date", "code"],
        "agg": {"m3": "mean(m3)", "m7": "mean(m7)", "r": "mean(r)"},
    })))
    .unwrap();
    let out = run(&mut w.view, None, &search).unwrap();
    assert_eq!(out.columns, vec!["date", "code", "m3", "m7", "r"]);
    let mut known = 0;
    for row in &out.rows {
        let t = session_index(&w, row[0].as_str().unwrap());
        let k = CODES.iter().position(|c| id(c) == row[1]).unwrap();
        for (c, h) in [(2, 3), (3, 7)] {
            match forward_max(&w, k, t, h) {
                Some(m) => {
                    assert!(
                        (row[c].as_f64().unwrap() - m).abs() < 1e-12,
                        "{row:?} {h} {m}"
                    );
                    known += 1;
                }
                None => assert!(row[c].is_null(), "{row:?} {h}"),
            }
        }
        // The high is at least the close h sessions later.
        if let (Some(m), Some(r)) = (row[2].as_f64(), row[4].as_f64()) {
            assert!(m >= r - 1e-12, "{row:?}");
        }
    }
    assert!(known > 500, "{known}");
    // Instrument 2 has no row on sessions 30..=32: a window ending there keeps the price
    // (known), one across them skips them; one across the split (session 50) is known.
    let m7 = |t: usize| {
        let date = json!(w.sessions[t].to_string());
        out.rows
            .iter()
            .find(|r| r[0] == date && r[1] == json!(id(CODES[2])))
            .map(|r| r[3].clone())
    };
    let rows = &w.rows[2];
    let (mut ending, mut across) = (0, 0);
    for t in 15..45 {
        let Some(v) = m7(t) else { continue };
        if rows[t + 7].is_none() && rows[t + 1].is_some() {
            assert!(v.is_f64(), "{t} {v:?}");
            ending += 1;
        } else if (t + 1..t + 7).any(|s| rows[s].is_none()) && rows[t + 1].is_some() {
            assert!(v.is_f64(), "{t} {v:?}");
            across += 1;
        }
    }
    assert!(ending >= 2 && across >= 2, "{ending} {across}");
    // A day with a close but no high, and a day without a trade, are skipped inside the
    // window and keep the price at its end.
    let m7_of = |k: usize, t: usize| {
        let date = json!(w.sessions[t].to_string());
        out.rows
            .iter()
            .find(|r| r[0] == date && r[1] == json!(id(CODES[k])))
            .map(|r| r[3].clone())
    };
    for (k, s) in [HIGH_NULL, NO_TRADE] {
        let skipped: Vec<Value> = (s - 6..s - 1).filter_map(|t| m7_of(k, t)).collect();
        assert!(
            skipped.len() == 5 && skipped.iter().all(Value::is_f64),
            "{skipped:?}"
        );
        assert!(m7_of(k, s - 7).unwrap().is_f64());
    }
    // A window ending at or after the delisting is unknown; one ending before it is known.
    let (k, s) = DELISTED;
    assert!(m7_of(k, s - 8).unwrap().is_f64());
    for t in s - 7..s - 1 {
        assert!(m7_of(k, t).unwrap().is_null(), "{t}");
    }
    let split: Vec<Value> = (43..50).filter_map(m7).collect();
    assert!(
        split.len() >= 5 && split.iter().all(Value::is_f64),
        "{split:?}"
    );
    // Refused outside `agg` like the other measures.
    for extra in [
        json!({"let": {"x": "fwd_max_return(5)"}}),
        json!({"where": "fwd_max_return(5) > 1"}),
    ] {
        assert_eq!(compile(&query(extra)).err().unwrap().code, "QQL_LOOKAHEAD");
    }
    // The same with one month per window.
    w.view.set_window_bytes(1);
    assert_eq!(run(&mut w.view, None, &search).unwrap(), out);
}

/// The medians and quantiles of an expression several aggregations ask for share its values
/// across the tables: each table is the same as asked on its own.
#[test]
fn shared_quantiles_are_each_tables_own() {
    let mut w = world();
    let tables = [
        (
            json!(["bucket(prox, 2)", "month(date)"]),
            json!({"med": "median(r)", "q9": "quantile(r, 0.9)", "n": "count()"}),
        ),
        (
            json!(["year(date)"]),
            json!({"q1": "quantile(r, 0.1)", "m": "mean(r)"}),
        ),
        (json!(["code"]), json!({"med": "median(r)"})),
        // More than 256 groups: the rows' groups widen while the days go.
        (json!(["code", "date"]), json!({"med": "median(r)"})),
        (
            json!(["bucket(prox, 3)"]),
            json!({"qp": "quantile(prox, 0.5)"}),
        ),
    ];
    let together = run(
        &mut w.view,
        None,
        &compile(&query(json!({
            "group_by": tables[0].0, "agg": tables[0].1,
            "tables": tables[1..].iter().enumerate().map(|(k, (g, a))| json!({"name": format!("t{k}"), "group_by": g, "agg": a, "limit": 1000})).collect::<Vec<_>>(),
        })))
        .unwrap(),
    )
    .unwrap();
    let alone = |w: &mut World, (group_by, agg): &(Value, Value)| {
        run(
            &mut w.view,
            None,
            &compile(&query(json!({"group_by": group_by, "agg": agg}))).unwrap(),
        )
        .unwrap()
    };
    let first = alone(&mut w, &tables[0]);
    assert_eq!(
        (&together.columns, &together.rows),
        (&first.columns, &first.rows)
    );
    let med = together.columns.iter().position(|c| c == "med").unwrap();
    assert!(together.rows.iter().any(|row| row[med].is_number()));
    for (table, asked) in together.tables.iter().zip(&tables[1..]) {
        let own = alone(&mut w, asked);
        assert_eq!(
            (&table.columns, &table.rows),
            (&own.columns, &own.rows),
            "{}",
            table.name
        );
    }
}

/// Conditions in the aggregations (comparisons, `&`/`|`/`!` in three values and
/// `if(c, x)`) agree with the detail rows.
#[test]
fn conditional_aggregations_agree_with_the_detail_rows() {
    let mut w = world();
    let detail = run(&mut w.view, None, &compile(&per_row(json!({}))).unwrap()).unwrap();
    let grouped = run(
        &mut w.view,
        None,
        &compile(&query(json!({
            "group_by": ["month(date)"],
            "agg": {
                "both": "mean(r > 0 & prox >= 0.99)",
                "either": "mean(!(r > 0) | prox == 1)",
                "cm": "mean(if(prox >= 0.99, r))",
                "cn": "known(if(prox >= 0.99, r))",
                "cq": "quantile(if(r > 0, r), 0.5)",
            },
        })))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        grouped.columns,
        vec!["month(date)", "both", "cm", "cn", "cq", "either"]
    );
    let mut months: BTreeMap<String, Vec<(f64, f64)>> = BTreeMap::new();
    for row in &detail.rows {
        months
            .entry(row[0].as_str().unwrap()[..7].to_owned())
            .or_default()
            .push((
                row[2].as_f64().unwrap_or(f64::NAN),
                row[3].as_f64().unwrap_or(f64::NAN),
            ));
    }
    assert_eq!(grouped.rows.len(), months.len());
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let close = |a: &Value, b: f64| assert!((a.as_f64().unwrap() - b).abs() < 1e-12, "{a} {b}");
    for (row, (month, rows)) in grouped.rows.iter().zip(&months) {
        assert_eq!(row[0], json!(month));
        // Three values: false wins `&`, true wins `|`; otherwise unknown is unknown.
        let and = |a: Option<bool>, b: Option<bool>| match (a, b) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        };
        let or = |a: Option<bool>, b: Option<bool>| match (a, b) {
            (Some(true), _) | (_, Some(true)) => Some(true),
            (Some(false), Some(false)) => Some(false),
            _ => None,
        };
        let known = |v: f64| v.is_finite();
        let share = |c: Vec<Option<bool>>| {
            let known: Vec<f64> = c
                .iter()
                .flatten()
                .map(|&t| f64::from(u8::from(t)))
                .collect();
            mean(&known)
        };
        let both = rows
            .iter()
            .map(|&(p, r)| and(known(r).then_some(r > 0.0), known(p).then_some(p >= 0.99)))
            .collect();
        close(&row[1], share(both));
        let either = rows
            .iter()
            .map(|&(p, r)| or(known(r).then_some(r <= 0.0), known(p).then_some(p == 1.0)))
            .collect();
        close(&row[5], share(either));
        let picked: Vec<f64> = rows
            .iter()
            .filter(|&&(p, r)| known(p) && p >= 0.99 && known(r))
            .map(|&(_, r)| r)
            .collect();
        close(&row[2], mean(&picked));
        close(&row[3], picked.len() as f64);
        let mut up: Vec<f64> = rows
            .iter()
            .map(|r| r.1)
            .filter(|&r| known(r) && r > 0.0)
            .collect();
        up.sort_by(f64::total_cmp);
        let median = if up.len() % 2 == 1 {
            up[up.len() / 2]
        } else {
            (up[up.len() / 2 - 1] + up[up.len() / 2]) / 2.0
        };
        close(&row[4], median);
    }
    // A let whose value is a Condition reads as a condition, and a number does not.
    let with_let = run(
        &mut w.view,
        None,
        &compile(&query(json!({
            "let": {"prox": "s.adj_close / rolling_max(s.adj_close, 5)", "hi": "prox >= 0.99"},
            "group_by": ["month(date)"],
            "agg": {"both": "mean(r > 0 & hi)"},
        })))
        .unwrap(),
    )
    .unwrap();
    for (a, b) in with_let.rows.iter().zip(&grouped.rows) {
        assert_eq!(a[1], b[1]);
    }
    let code = compile(&query(json!({
        "group_by": ["month(date)"], "agg": {"x": "mean(r & prox)"},
    })))
    .err()
    .unwrap()
    .code;
    assert_eq!(code, "QQL_TYPE_MISMATCH");
}

#[test]
fn aggregations_agree_with_the_detail_rows() {
    let mut w = world();
    let detail = run(&mut w.view, None, &compile(&per_row(json!({}))).unwrap()).unwrap();
    let grouped = run(
        &mut w.view,
        None,
        &compile(&query(json!({
            "group_by": ["bucket(prox, 2)", "month(date)"],
            "agg": {
                "n": "count()", "days": "days()", "m": "mean(r)", "sd": "std(r)",
                "med": "median(r)", "dm": "daily_mean(r - 0.01)",
                "ic": "rank_corr(prox, r)", "lo": "min(r)", "hi": "max(r)",
            },
        })))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        grouped.columns,
        vec![
            "bucket(prox, 2)",
            "month(date)",
            "days",
            "dm",
            "hi",
            "ic",
            "lo",
            "m",
            "med",
            "n",
            "sd"
        ]
    );
    assert_eq!(grouped.total_rows, detail.total_rows);
    // Recompute from the detail rows: per day, the bucket by average rank of prox.
    let mut by_day: BTreeMap<String, Vec<(f64, Option<f64>)>> = BTreeMap::new();
    for row in &detail.rows {
        by_day
            .entry(row[0].as_str().unwrap().to_owned())
            .or_default()
            .push((row[2].as_f64().unwrap_or(f64::NAN), row[3].as_f64()));
    }
    type Key = (Option<i64>, String);
    let mut groups: BTreeMap<Key, Vec<(String, f64, Option<f64>)>> = BTreeMap::new();
    for (date, rows) in &by_day {
        let known: Vec<f64> = rows.iter().map(|r| r.0).filter(|v| v.is_finite()).collect();
        for (p, r) in rows {
            let bucket = p.is_finite().then(|| {
                let below = known.iter().filter(|v| *v < p).count() as f64;
                let equal = known.iter().filter(|v| *v == p).count() as f64;
                let rank = below + (equal + 1.0) / 2.0;
                (((rank - 1.0) / known.len() as f64 * 2.0).floor() as i64).min(1) + 1
            });
            groups
                .entry((bucket, date[..7].to_owned()))
                .or_default()
                .push((date.clone(), *p, *r));
        }
    }
    assert_eq!(grouped.total_groups, Some(groups.len()));
    for (row, ((bucket, month), rows)) in grouped.rows.iter().zip(&groups) {
        assert_eq!(row[0], json!(bucket), "{row:?}");
        assert_eq!(row[1], json!(month));
        assert_eq!(row[9], json!(rows.len()));
        let rs: Vec<f64> = rows.iter().filter_map(|r| r.2).collect();
        let mean = rs.iter().sum::<f64>() / rs.len() as f64;
        assert!((row[7].as_f64().unwrap() - mean).abs() < 1e-12);
        let sd =
            (rs.iter().map(|r| (r - mean).powi(2)).sum::<f64>() / (rs.len() - 1) as f64).sqrt();
        assert!((row[10].as_f64().unwrap() - sd).abs() < 1e-12);
        let lo = rs.iter().copied().fold(f64::INFINITY, f64::min);
        assert_eq!(row[6].as_f64().unwrap(), lo);
        let days: std::collections::BTreeSet<&String> = rows.iter().map(|r| &r.0).collect();
        assert_eq!(row[2], json!(days.len()));
        // daily_mean: mean over days of the day's mean.
        let mut daily = Vec::new();
        for d in &days {
            let v: Vec<f64> = rows
                .iter()
                .filter(|r| &r.0 == *d)
                .filter_map(|r| r.2)
                .map(|r| r - 0.01)
                .collect();
            if !v.is_empty() {
                daily.push(v.iter().sum::<f64>() / v.len() as f64);
            }
        }
        let dm = daily.iter().sum::<f64>() / daily.len() as f64;
        assert!((row[3].as_f64().unwrap() - dm).abs() < 1e-12);
    }
}

/// Spearman's correlation from scratch: Pearson's of the average ranks.
fn spearman(pairs: &[(f64, f64)]) -> f64 {
    let ranks = |v: Vec<f64>| -> Vec<f64> {
        v.iter()
            .map(|x| {
                let below = v.iter().filter(|y| *y < x).count() as f64;
                let equal = v.iter().filter(|y| *y == x).count() as f64;
                below + (equal + 1.0) / 2.0
            })
            .collect()
    };
    let a = ranks(pairs.iter().map(|p| p.0).collect());
    let b = ranks(pairs.iter().map(|p| p.1).collect());
    let n = a.len() as f64;
    let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
    let cov: f64 = a.iter().zip(&b).map(|(x, y)| (x - ma) * (y - mb)).sum();
    let va: f64 = a.iter().map(|x| (x - ma).powi(2)).sum();
    let vb: f64 = b.iter().map(|y| (y - mb).powi(2)).sum();
    cov / (va * vb).sqrt()
}

/// `t_nonoverlap` takes days spaced by `h`: closer than the horizon of the measure it reads
/// they share their holding days and the t comes out too large, so it is refused.
#[test]
fn t_nonoverlap_closer_than_the_measures_horizon_is_refused() {
    let with = |agg: &str| {
        compile(&query(json!({
            "group_by": ["month(date)"],
            "agg": {"t": agg},
        })))
    };
    // `r` is `fwd_return(3)`.
    for agg in [
        "t_nonoverlap(daily_mean(r), 2)",
        "t_nonoverlap(rank_corr(prox, r), 1)",
        "t_nonoverlap(daily_excess(r), 2)",
    ] {
        let Err(error) = with(agg) else {
            panic!("{agg} should be refused");
        };
        assert_eq!(error.code, "QQL_INVALID_QUERY", "{agg}");
        assert!(error.message.contains("3日"), "{}", error.message);
    }
    // The horizon itself, a longer spacing, and a value that reads no measure are fine.
    for agg in [
        "t_nonoverlap(daily_mean(r), 3)",
        "t_nonoverlap(daily_mean(r), 5)",
        "t_nonoverlap(daily_mean(prox), 1)",
    ] {
        if let Err(e) = with(agg) {
            panic!("{agg}: {e:?}");
        }
    }
}

#[test]
fn rank_correlations_agree_with_a_separate_calculation() {
    let mut w = world();
    let detail = run(&mut w.view, None, &compile(&per_row(json!({}))).unwrap()).unwrap();
    let grouped = run(
        &mut w.view,
        None,
        &compile(&query(json!({
            "group_by": ["month(date)"],
            "agg": {"ic": "rank_corr(prox, r)", "t": "t_nonoverlap(rank_corr(prox, r), 3)"},
        })))
        .unwrap(),
    )
    .unwrap();
    // Per month, the day's correlation over the rows with both values (NaN under 3).
    let mut months: BTreeMap<String, BTreeMap<String, Vec<(f64, f64)>>> = BTreeMap::new();
    for row in &detail.rows {
        let date = row[0].as_str().unwrap();
        let pairs = months
            .entry(date[..7].to_owned())
            .or_default()
            .entry(date.to_owned())
            .or_default();
        if let (Some(p), Some(r)) = (row[2].as_f64(), row[3].as_f64()) {
            pairs.push((p, r));
        }
    }
    assert_eq!(grouped.rows.len(), months.len());
    let mut checked = 0;
    for (row, (month, days)) in grouped.rows.iter().zip(&months) {
        assert_eq!(row[0], json!(month));
        let series: Vec<f64> = days
            .values()
            .map(|pairs| {
                if pairs.len() < 3 {
                    f64::NAN
                } else {
                    spearman(pairs)
                }
            })
            .collect();
        let known: Vec<f64> = series.iter().copied().filter(|v| v.is_finite()).collect();
        if known.is_empty() {
            assert!(row[1].is_null(), "{row:?}");
            continue;
        }
        let ic = known.iter().sum::<f64>() / known.len() as f64;
        assert!(
            (row[1].as_f64().unwrap() - ic).abs() < 1e-12,
            "{row:?} {ic}"
        );
        // t_nonoverlap: the mean over the 3 offsets of every 3rd day's t.
        let mut ts = Vec::new();
        for offset in 0..3 {
            let x: Vec<f64> = series[offset..]
                .iter()
                .step_by(3)
                .copied()
                .filter(|v| v.is_finite())
                .collect();
            if x.len() > 2 {
                let n = x.len() as f64;
                let m = x.iter().sum::<f64>() / n;
                let sd = (x.iter().map(|v| (v - m).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
                ts.push(m / sd * n.sqrt());
            }
        }
        if !ts.is_empty() {
            let t = ts.iter().sum::<f64>() / ts.len() as f64;
            assert!((row[2].as_f64().unwrap() - t).abs() < 1e-9, "{row:?} {t}");
            checked += 1;
        }
    }
    assert!(checked >= 3, "{checked}");
}

#[test]
fn excess_returns_without_a_population_are_unknown() {
    let mut w = world();
    let out = run(
        &mut w.view,
        None,
        &compile(&per_row(json!({
            "period": {"from": "2024-04-15", "to": "2024-04-30"},
            "measure": {"r": "fwd_excess(3)"},
        })))
        .unwrap(),
    )
    .unwrap();
    let mut by_day: BTreeMap<String, Vec<Option<f64>>> = BTreeMap::new();
    for row in &out.rows {
        by_day
            .entry(row[0].as_str().unwrap().to_owned())
            .or_default()
            .push(row[3].as_f64());
    }
    // The last 3 sessions have no forward return for anyone: the day's mean has no
    // population, and every excess return is unknown (not an error, not 0).
    let days: Vec<&String> = by_day.keys().collect();
    for d in &days[days.len() - 3..] {
        assert!(by_day[*d].iter().all(Option::is_none), "{d}");
    }
    // Before them, the excess returns of a day sum to 0.
    for d in &days[..days.len() - 3] {
        let xs: Vec<f64> = by_day[*d].iter().flatten().copied().collect();
        assert!(!xs.is_empty());
        assert!(xs.iter().sum::<f64>().abs() < 1e-12, "{d} {xs:?}");
    }
}

#[test]
fn one_group_without_group_by() {
    let mut w = world();
    let out = run(
        &mut w.view,
        None,
        &compile(&query(
            json!({"agg": {"n": "count()", "ic": "t_nonoverlap(rank_corr(prox, r), 3)"}}),
        ))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(out.columns, vec!["ic", "n"]);
    assert_eq!(out.rows.len(), 1);
    assert_eq!(out.total_groups, Some(1));
    assert!(out.rows[0][0].is_number());
}

#[test]
fn a_let_no_aggregation_reads_is_not_evaluated() {
    let mut w = world();
    // `far` needs more history than the data has: read, it refuses the search.
    let far = json!({"prox": "s.adj_close / rolling_max(s.adj_close, 5)", "far": "rolling_mean(s.close, 2000)"});
    let error = run(
        &mut w.view,
        None,
        &compile(&detail_query(json!({"let": far}))).unwrap(),
    )
    .unwrap_err();
    assert_eq!(error.code, "DSL_INSUFFICIENT_HISTORY");
    // No start works for 2000 sessions of history in this data: said as a field, null.
    assert_eq!(error.earliest_from, Some(None));
    // A shorter warm-up has a day to start on, and the field names it.
    let near = json!({"near": "rolling_mean(s.close, 30)"});
    let error = run(
        &mut w.view,
        None,
        &compile(&detail_query(
            json!({"let": near, "period": {"from": "2024-01-02", "to": "2024-03-29"}}),
        ))
        .unwrap(),
    )
    .unwrap_err();
    assert_eq!(error.code, "DSL_INSUFFICIENT_HISTORY");
    let day = error
        .earliest_from
        .clone()
        .unwrap()
        .expect("a day to start on");
    assert!(error.message.contains(&day), "{} {day}", error.message);
    // Unread (every table aggregates, and none names it), it is not evaluated: the result is
    // that of the search without it. `prox` is read by a key only (its root is shared).
    let tables = json!([{"name": "by_year", "group_by": ["year(date)"], "agg": {"r": "mean(r)"}}]);
    let grouped = |lets: Value| {
        query(json!({
            "let": lets,
            "where": "prox > 0.9",
            "group_by": ["bucket(prox, 3)"],
            "agg": {"n": "count()", "r": "mean(r)"},
            "tables": tables,
        }))
    };
    let with = run(&mut w.view, None, &compile(&grouped(far.clone())).unwrap()).unwrap();
    let without = run(
        &mut w.view,
        None,
        &compile(&grouped(json!({"prox": far["prox"]}))).unwrap(),
    )
    .unwrap();
    assert_eq!(with.rows, without.rows);
    assert_eq!(with.tables[0].rows, without.tables[0].rows);
    assert!(!with.rows.is_empty());
    // Its text is still checked.
    let error = compile(&grouped(json!({"prox": far["prox"], "bad": "s.nope"})))
        .err()
        .unwrap();
    assert_eq!(error.code, "DSL_UNKNOWN_ASSET_FIELD");
    // ... and refused when it reads a measure (look-ahead).
    let error = compile(&grouped(
        json!({"prox": far["prox"], "ahead": "fwd_return(5)"}),
    ))
    .err()
    .unwrap();
    assert_eq!(error.code, "QQL_LOOKAHEAD");
    // A let read only through another let (`base` by `twice`) is evaluated as part of it.
    let twice = |lets: Value| {
        query(json!({
            "let": lets,
            "group_by": ["year(date)"],
            "agg": {"m": "mean(twice)", "k": "known(twice)"},
            "universe": "all",
        }))
    };
    let through = run(
        &mut w.view,
        None,
        &compile(&twice(
            json!({"base": far["prox"], "twice": "base * 2", "far": far["far"]}),
        ))
        .unwrap(),
    )
    .unwrap();
    let direct = run(
        &mut w.view,
        None,
        &compile(&twice(
            json!({"twice": format!("({}) * 2", far["prox"].as_str().unwrap())}),
        ))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(through.rows, direct.rows);
    assert!(through.rows[0][2].as_f64().unwrap() > 0.0);
}

#[test]
fn look_ahead_is_refused_before_anything_is_read() {
    for extra in [
        json!({"where": "r > 0"}),
        json!({"let": {"x": "fwd_return(5)"}}),
        json!({"let": {"x": "s.close", "y": "x + r"}}),
        json!({"group_by": ["bucket(r, 5)"], "agg": {"n": "count()"}}),
        json!({"group_by": ["regime(fwd_excess(3) > 0)"], "agg": {"n": "count()"}}),
        // A detail (no agg) cannot output a measure or be ordered by one.
        json!({}),
        json!({"order_by": ["r desc"], "limit": 5}),
    ] {
        let error = compile(&query(extra.clone())).err().unwrap();
        assert_eq!(error.code, "QQL_LOOKAHEAD", "{extra} {error}");
    }
    // The measure columns are readable in agg.
    assert!(
        compile(&query(
            json!({"group_by": ["year(date)"], "agg": {"m": "mean(r)"}})
        ))
        .is_ok()
    );
}

#[test]
fn refusals() {
    let code = |extra: Value| compile(&query(extra)).err().unwrap().code;
    assert_eq!(code(json!({"limit": 10001})), "QQL_LIMIT_EXCEEDED");
    // The template's old name is no kind any more (no alias).
    assert_eq!(code(json!({"kind": "signal"})), "QQL_INVALID_QUERY");
    assert_eq!(code(json!({"bogus": 1})), "QQL_INVALID_QUERY");
    assert_eq!(code(json!({"let": {"a": "b", "b": "a"}})), "QQL_LET_CYCLE");
    assert_eq!(
        code(json!({"let": {"date": "s.close"}})),
        "QQL_INVALID_NAME"
    );
    assert_eq!(
        code(json!({"group_by": ["year(date)"], "agg": {"x": "mean(r > 0 > 1)"}})),
        "QQL_INVALID_EXPRESSION"
    );
    assert_eq!(code(json!({"where": "s.close"})), "QQL_TYPE_MISMATCH");
    assert_eq!(
        code(json!({"let": {"x": "s.nope"}})),
        "DSL_UNKNOWN_ASSET_FIELD"
    );
    assert_eq!(
        code(json!({"measure": {"r": "fwd_return(0)"}})),
        "QQL_INVALID_EXPRESSION"
    );
    assert_eq!(
        code(json!({"group_by": ["year(date)"]})),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(
        code(json!({"group_by": ["year(date)"], "agg": {"m": "mean(zz)"}})),
        "QQL_INVALID_EXPRESSION"
    );
    assert_eq!(
        code(json!({"inputs": "input primary s: equity_bar\ns.close"})),
        "QQL_INVALID_QUERY"
    );
    let mut w = world();
    let search = compile(&detail_query(json!({"universe": "in_budget"}))).unwrap();
    assert_eq!(
        run(&mut w.view, None, &search).unwrap_err().code,
        "SETTINGS_REQUIRED"
    );
}

/// The same universe is the same query: the market codes are sorted and all three are none.
#[test]
fn the_market_restriction_is_normalized_in_the_query_id() {
    let with = |inputs: &str| {
        compile(&detail_query(
            json!({"where": "prox >= 0.97", "inputs": inputs}),
        ))
        .unwrap()
    };
    let default = compile(&detail_query(json!({"where": "prox >= 0.97"}))).unwrap();
    let two = with("input primary s: equity_bar markets 111,112");
    assert_eq!(
        two.id,
        with("input primary s: equity_bar markets 112, 111").id
    );
    assert_ne!(two.id, default.id);
    assert_ne!(two.id, with("input primary s: equity_bar markets 111").id);
    let all = with("input primary s: equity_bar markets 113,112,111");
    assert_eq!(all.id, default.id);
    assert_eq!(all.canonical, default.canonical);
    assert_eq!(two.restriction().markets.codes(), vec![111, 112]);
    assert!(default.restriction().markets.is_all());
}

/// The industry and size-category axes are part of the question the same way.
#[test]
fn the_sector_and_scale_restrictions_are_normalized_in_the_query_id() {
    let with = |inputs: &str| {
        compile(&detail_query(
            json!({"where": "prox >= 0.97", "inputs": inputs}),
        ))
        .unwrap()
    };
    let default = compile(&detail_query(json!({"where": "prox >= 0.97"}))).unwrap();
    let two = with("input primary s: equity_bar scales large70, core30 sectors 3700,0050");
    assert_eq!(
        two.id,
        with("input primary s: equity_bar sectors 0050,3700 scales core30,large70").id
    );
    assert_ne!(two.id, default.id);
    assert_ne!(
        two.id,
        with("input primary s: equity_bar sectors 0050,3700").id
    );
    assert_eq!(two.restriction().sectors.codes(), vec!["0050", "3700"]);
    assert_eq!(two.restriction().scales.words(), vec!["core30", "large70"]);
    let all = with("input primary s: equity_bar scales core30,large70,mid400,small1,small2");
    assert_eq!(all.id, default.id);
}

#[test]
fn the_canonical_form_does_not_depend_on_spelling_and_defaults() {
    let a = compile(&detail_query(json!({"where": "prox >= 0.97"}))).unwrap();
    let b = compile(&json!({
        "where": "  prox >= 0.97 ",
        "limit": 1000,
        "universe": "all",
        "let": {"prox": "s.adj_close / rolling_max(s.adj_close, 5)"},
        "inputs": "input primary s: equity_bar",
        "period": {"to": "2024-04-30", "from": "2024-01-15"},
        "kind": "search",
    }))
    .unwrap();
    assert_eq!(a.id, b.id);
    assert_eq!(a.canonical, b.canonical);
    let c = compile(&detail_query(json!({"where": "prox >= 0.98"}))).unwrap();
    assert_ne!(a.id, c.id);
}

#[test]
fn limits_truncate_and_order() {
    let mut w = world();
    let out = run(
        &mut w.view,
        None,
        &compile(&per_row(json!({"limit": 5, "order_by": ["r desc"]}))).unwrap(),
    )
    .unwrap();
    assert_eq!(out.rows.len(), 5);
    assert!(out.truncated);
    let all = run(&mut w.view, None, &compile(&per_row(json!({}))).unwrap()).unwrap();
    let mut rs: Vec<f64> = all.rows.iter().filter_map(|r| r[3].as_f64()).collect();
    rs.sort_by(|a, b| b.total_cmp(a));
    let top: Vec<f64> = out.rows.iter().map(|r| r[3].as_f64().unwrap()).collect();
    assert_eq!(top, rs[..5]);
    assert_eq!(out.total_rows, all.total_rows);
}

#[test]
fn budget_universe_and_market_regime() {
    let mut w = world();
    let settings = Settings {
        target_gross_budget_jpy: 1_000_000,
        minimum_purchasable_lots: 1,
    };
    let all = run(
        &mut w.view,
        Some(&settings),
        &compile(&query(
            json!({"group_by": ["code"], "agg": {"n": "count()"}}),
        ))
        .unwrap(),
    )
    .unwrap();
    let budget = run(
        &mut w.view,
        Some(&settings),
        &compile(&query(
            json!({"universe": "in_budget", "group_by": ["code"], "agg": {"n": "count()"}}),
        ))
        .unwrap(),
    )
    .unwrap();
    let codes =
        |out: &qrp_qql::Output| -> Vec<Value> { out.rows.iter().map(|r| r[0].clone()).collect() };
    assert!(codes(&all).contains(&json!(id(CODES[5]))));
    assert!(!codes(&budget).contains(&json!(id(CODES[5]))));
    assert_eq!(codes(&budget).len(), 5);
    let regime = run(
        &mut w.view,
        None,
        &compile(&query(json!({
            "group_by": ["regime(mean(pct_change(s.adj_close, 1)) > 0)"],
            "agg": {"n": "count()", "days": "days()"},
        })))
        .unwrap(),
    )
    .unwrap();
    let days: u64 = regime.rows.iter().map(|r| r[1].as_u64().unwrap()).sum();
    assert_eq!(days as usize, regime.sessions.count);
    assert_eq!(regime.rows.len(), 2);
}

#[test]
fn results_do_not_depend_on_the_windows() {
    let mut w = world();
    let q = query(json!({
        "let": {"prox": "s.adj_close / rolling_max(s.adj_close, 5)", "rk": "rank(pct_change(s.adj_close, 3))"},
        "group_by": ["bucket(rk, 3)", "year(date)"],
        "agg": {"n": "count()", "m": "mean(r)", "ic": "rank_corr(prox, r)", "t": "t_nonoverlap(daily_mean(r), 3)"},
    }));
    let search = compile(&q).unwrap();
    let one = run(&mut w.view, None, &search).unwrap();
    // One month per window.
    w.view.set_window_bytes(1);
    let many = run(&mut w.view, None, &search).unwrap();
    assert_eq!(one, many);
    // The search shrinks the budget for its roots only while it runs.
    assert_eq!(w.view.window_bytes(), 1);
    let detail = compile(&detail_query(json!({}))).unwrap();
    w.view.set_window_bytes(1);
    let a = run(&mut w.view, None, &detail).unwrap();
    w.view.set_window_bytes(192 << 20);
    let b = run(&mut w.view, None, &detail).unwrap();
    assert_eq!(a, b);
}

#[test]
fn history_appends_lines() {
    let dir = tempfile::tempdir().unwrap();
    let history = History::new(dir.path());
    assert!(history.read().unwrap().is_empty());
    for k in 0..2 {
        history
            .append(&qrp_qql::Entry {
                at: format!("2026-10-25T00:00:0{k}Z"),
                caller: "ai".into(),
                query_id: Some("x".into()),
                run_id: None,
                query: json!({}),
                code: "c".into(),
                view: json!({"number": 1}),
                settings: Value::Null,
                named: None,
                sharpes: None,
                data_series: None,
                outcome: "OK".into(),
                elapsed_ms: 1,
                result_digest: None,
                result: (k == 1).then(|| json!({"code": "QQL_LOOKAHEAD"})),
            })
            .unwrap();
    }
    let entries = history.read().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1]["at"], "2026-10-25T00:00:01Z");
    // A run that succeeded has no result in its line; a refusal keeps its error.
    assert!(entries[0].get("result").is_none(), "{}", entries[0]);
    assert_eq!(entries[1]["result"]["code"], "QQL_LOOKAHEAD");
    // A line written before, with the result itself, still reads.
    let old = json!({"at": "2026-10-24T00:00:00Z", "outcome": "OK", "result": {"rows": [[1]]}});
    let text = std::fs::read_to_string(history.path()).unwrap();
    std::fs::write(history.path(), format!("{old}\n{text}")).unwrap();
    let entries = history.read().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0]["result"]["rows"], json!([[1]]));
}

#[test]
fn matched_samples_draw_the_days_count_from_the_pool() {
    let mut w = world();
    let aggs = json!({
        "n": "count()", "days": "days()", "m": "mean(r)",
        "mn": "matched(count())", "md": "matched(days())", "mm": "matched(mean(r))",
        "ms": "matched_sd(mean(r))", "mq": "matched_quantile(mean(r), 0.5)",
    });
    let q = |sample: Value| {
        query(json!({
            "where": "prox >= 0.99",
            "sample_matched": sample,
            "group_by": ["year(date)"],
            "agg": aggs.clone(),
        }))
    };
    let at = |out: &qrp_qql::Output, name: &str| -> f64 {
        let k = out.columns.iter().position(|c| c == name).unwrap();
        out.rows[0][k].as_f64().unwrap()
    };
    let search = compile(&q(json!({"seeds": 7, "seed": 3}))).unwrap();
    let out = run(&mut w.view, None, &search).unwrap();
    // Each seed draws the day's count of rows, on the days that have rows.
    assert_eq!(at(&out, "mn"), at(&out, "n"));
    assert_eq!(at(&out, "md"), at(&out, "days"));
    assert!(at(&out, "ms") > 0.0);
    let (mm, mq) = (at(&out, "mm"), at(&out, "mq"));
    assert!(mm.is_finite() && mq.is_finite());
    // The draws depend on the seed only, not on the windows.
    assert_eq!(run(&mut w.view, None, &search).unwrap(), out);
    w.view.set_window_bytes(1);
    assert_eq!(run(&mut w.view, None, &search).unwrap(), out);
    w.view.set_window_bytes(192 << 20);
    let other = run(
        &mut w.view,
        None,
        &compile(&q(json!({"seeds": 7, "seed": 4}))).unwrap(),
    )
    .unwrap();
    assert_ne!(at(&other, "mm"), mm);
    // A pool of the rows themselves draws them all: every seed is the rows' value.
    let all = compile(&q(json!({"pool": "prox >= 0.99"}))).unwrap();
    let out = run(&mut w.view, None, &all).unwrap();
    assert!((at(&out, "mm") - at(&out, "m")).abs() < 1e-15);
    assert!(at(&out, "ms") < 1e-15);
    assert_eq!(
        all.canonical["sample_matched"],
        json!({"pool": "prox >= 0.99", "seeds": 20, "seed": 0})
    );
    // The drawn rows' exit returns are computed for them (the rows of `where` and the
    // pool's differ here).
    let exits = |pool: &str| {
        query(json!({
            "where": "prox >= 0.99",
            "exits": {"two": {"exit_held": "position.bars_held >= 2", "horizon": 5}},
            "measure": {"x": "exit_return(two)"},
            "sample_matched": {"pool": pool},
            "agg": {"e": "mean(x)", "me": "matched(mean(x))"},
        }))
    };
    let same = run(&mut w.view, None, &compile(&exits("prox >= 0.99")).unwrap()).unwrap();
    assert!((at(&same, "me") - at(&same, "e")).abs() < 1e-15);
    let wide = run(&mut w.view, None, &compile(&exits("prox >= 0")).unwrap()).unwrap();
    assert!(at(&wide, "me").is_finite());
    assert_ne!(at(&wide, "me"), at(&wide, "e"));
}

/// Pivots from `value_when` and `lag` alone (no function of their own): a price low
/// confirmed `K` sessions later, the last two of them, and the oscillator at each.
#[test]
fn pivot_lows_and_the_previous_one_are_written_with_value_when() {
    const K: usize = 3;
    let mut w = world();
    let start = "start=\"2024-01-22T00:00:00Z\"";
    let pivot = format!(
        "lag(s.adj_close, {K}) < lag(rolling_min(s.adj_close, {K}), {}) & lag(s.adj_close, {K}) <= rolling_min(s.adj_close, {K})",
        K + 1
    );
    let q = json!({
        "kind": "search",
        "period": {"from": "2024-01-29", "to": "2024-04-30"},
        "codes": [CODES[0]],
        "let": {
            "osc": "(s.adj_close - rolling_mean(s.adj_close, 10)) / rolling_std(s.adj_close, 10)",
            "low": format!("value_when({pivot}, lag(s.adj_close, {K}), {start})"),
            "low_before": format!("value_when({pivot}, lag(value_when({pivot}, lag(s.adj_close, {K}), {start}), 1), {start})"),
            "osc_at": format!("value_when({pivot}, lag(osc, {K}), {start})"),
            "osc_before": format!("value_when({pivot}, lag(value_when({pivot}, lag(osc, {K}), {start}), 1), {start})"),
        },
        "limit": 1000,
    });
    let out = run(&mut w.view, None, &compile(&q).unwrap()).unwrap();
    let col = |name: &str| out.columns.iter().position(|c| c == name).unwrap();
    // The same by brute force on the closes: a pivot at session `t - K` is known at `t`
    // when its close is the lowest of the 2K+1 sessions up to `t`.
    let closes: Vec<f64> = (0..w.sessions.len()).map(|t| close_of(0, t)).collect();
    let first = w
        .sessions
        .iter()
        .position(|&d| d >= day("2024-01-22"))
        .unwrap();
    let pivots: Vec<usize> = (first.max(2 * K)..closes.len())
        .filter(|&t| {
            let at = closes[t - K];
            // Strict on the left, so that a flat bottom stands once (at its first day).
            closes[t - 2 * K..t - K].iter().all(|&c| c > at)
                && closes[t - K + 1..=t].iter().all(|&c| c >= at)
        })
        .collect();
    assert!(pivots.len() >= 4, "{pivots:?}");
    // The adjusted close is the close times a product of factors: equal to 1e-12.
    let near = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (Some(a), Some(b)) => (a - b).abs() < 1e-9 * b.abs(),
        (a, b) => a == b,
    };
    let mut checked = 0;
    for row in &out.rows {
        let date = row[0].as_str().unwrap();
        let t = w
            .sessions
            .iter()
            .position(|d| d.to_string() == date)
            .unwrap();
        // The pivots known on `t` (a pivot is known on its own confirmation day).
        let known: Vec<usize> = pivots.iter().copied().filter(|&p| p <= t).collect();
        let (low, before) = (row[col("low")].as_f64(), row[col("low_before")].as_f64());
        match known.as_slice() {
            [] => {}
            [only] => {
                assert!(near(low, Some(closes[only - K])), "{date}");
                assert_eq!(before, None, "{date}");
            }
            [.., previous, last] => {
                assert!(near(low, Some(closes[last - K])), "{date}");
                assert!(near(before, Some(closes[previous - K])), "{date}");
                checked += 1;
            }
        }
    }
    assert!(checked > 20, "{checked}");
    // The oscillator columns compile and are known once two pivots are.
    assert!(out.rows.iter().any(|r| r[col("osc_before")].is_number()));
}

#[test]
fn matched_samples_by_strata_draw_the_days_count_within_each_stratum() {
    let mut w = world();
    let aggs = json!({
        "n": "count()", "m": "mean(r)",
        "mn": "matched(count())", "mm": "matched(mean(r))",
    });
    let q = |sample: Value, group_by: Value| {
        query(json!({
            "where": "prox >= 0.99",
            "sample_matched": sample,
            "group_by": group_by,
            "agg": aggs.clone(),
        }))
    };
    let col = |out: &qrp_qql::Output, name: &str| -> usize {
        out.columns.iter().position(|c| c == name).unwrap()
    };
    // Each stratum (the third of the universe by `prox`) draws as many rows as the rows
    // have in it, so the counts agree stratum by stratum and in all.
    let by = json!({"seeds": 5, "seed": 2, "by": ["bucket(prox, 3)"]});
    let search = compile(&q(by.clone(), json!(["stratum(1)"]))).unwrap();
    let out = run(&mut w.view, None, &search).unwrap();
    assert!(
        !out.rows.is_empty() && out.rows.len() <= 3,
        "{:?}",
        out.rows
    );
    let (stratum, n, mn) = (col(&out, "stratum(1)"), col(&out, "n"), col(&out, "mn"));
    for row in &out.rows {
        assert!(row[stratum].as_i64().is_some_and(|b| (1..=3).contains(&b)));
        assert_eq!(row[n].as_f64(), row[mn].as_f64(), "{row:?}");
    }
    let total = run(
        &mut w.view,
        None,
        &compile(&q(by.clone(), json!([]))).unwrap(),
    )
    .unwrap();
    assert_eq!(
        total.rows[0][col(&total, "n")].as_f64(),
        total.rows[0][col(&total, "mn")].as_f64()
    );
    // The draws depend on the seed only, not on the windows.
    assert_eq!(run(&mut w.view, None, &search).unwrap(), out);
    w.view.set_window_bytes(1);
    assert_eq!(run(&mut w.view, None, &search).unwrap(), out);
    w.view.set_window_bytes(192 << 20);
    // A pool of the rows themselves draws them all, so each stratum's draws are its rows.
    let all = json!({"pool": "prox >= 0.99", "by": ["bucket(prox, 3)"]});
    let out = run(
        &mut w.view,
        None,
        &compile(&q(all.clone(), json!(["stratum(1)"]))).unwrap(),
    )
    .unwrap();
    for row in &out.rows {
        let (m, mm) = (row[col(&out, "m")].as_f64(), row[col(&out, "mm")].as_f64());
        assert!(
            m.is_some() && (m.unwrap() - mm.unwrap()).abs() < 1e-15,
            "{row:?}"
        );
    }
    // Two keys: the stratum is the pair.
    let two = json!({"seeds": 5, "by": ["bucket(prox, 2)", "regime(s.volume > 0)"]});
    let out = run(
        &mut w.view,
        None,
        &compile(&q(two.clone(), json!(["stratum(1)", "stratum(2)"]))).unwrap(),
    )
    .unwrap();
    for row in &out.rows {
        assert_eq!(
            row[col(&out, "n")].as_f64(),
            row[col(&out, "mn")].as_f64(),
            "{row:?}"
        );
        assert_eq!(row[col(&out, "stratum(2)")], json!(true), "{row:?}");
    }
    // Without `by` the canonical form is as before; with it the keys are written.
    let plain = compile(&q(json!({"seeds": 5}), json!([]))).unwrap();
    assert_eq!(
        plain.canonical["sample_matched"],
        json!({"pool": null, "seeds": 5, "seed": 0})
    );
    assert_eq!(
        search.canonical["sample_matched"]["by"],
        json!(["bucket(prox, 3)"])
    );
}

#[test]
fn matched_sample_strata_keep_unknown_values_and_the_days_keys() {
    let mut w = world();
    let aggs =
        json!({"n": "count()", "mn": "matched(count())", "m": "mean(r)", "mm": "matched(mean(r))"});
    let col = |out: &qrp_qql::Output, name: &str| -> usize {
        out.columns.iter().position(|c| c == name).unwrap()
    };
    let go = |w: &mut World, sample: Value, group_by: Value| {
        let q = query(json!({
            "where": "prox >= 0.99", "sample_matched": sample, "group_by": group_by,
            "agg": aggs.clone(),
        }));
        run(&mut w.view, None, &compile(&q).unwrap()).unwrap()
    };
    // `zero` is unknown on every row (a division by zero): the rows of an unknown value
    // are the stratum of unknown values, drawn from the pool's own unknowns. The regime
    // `prox > 5` is false on every row.
    let zero = "bucket(s.adj_close / (s.volume - 1000), 2)";
    let out = go(
        &mut w,
        json!({"seeds": 4, "by": ["bucket(prox, 3)", zero]}),
        json!(["stratum(1)", "stratum(2)"]),
    );
    assert!(!out.rows.is_empty());
    for row in &out.rows {
        assert_eq!(row[col(&out, "stratum(2)")], Value::Null, "{row:?}");
        assert_eq!(
            row[col(&out, "n")].as_f64(),
            row[col(&out, "mn")].as_f64(),
            "{row:?}"
        );
    }
    let out = go(
        &mut w,
        json!({"seeds": 4, "by": ["bucket(prox, 3)", "regime(prox > 5)"]}),
        json!(["stratum(2)"]),
    );
    assert_eq!(out.rows.len(), 1);
    assert_eq!(out.rows[0][col(&out, "stratum(2)")], json!(false));
    assert_eq!(
        out.rows[0][col(&out, "n")].as_f64(),
        out.rows[0][col(&out, "mn")].as_f64()
    );
    // A key of the day beside a stratum: the groups are the year's strata.
    let out = go(
        &mut w,
        json!({"seeds": 4, "by": ["bucket(prox, 3)"]}),
        json!(["year(date)", "stratum(1)"]),
    );
    assert!(out.rows.len() > 1);
    for row in &out.rows {
        assert_eq!(row[col(&out, "year(date)")], json!(2024), "{row:?}");
        assert_eq!(
            row[col(&out, "n")].as_f64(),
            row[col(&out, "mn")].as_f64(),
            "{row:?}"
        );
    }
}

#[test]
fn matched_without_strata_is_as_it_was() {
    // The draws without `by` are those of the version before it: fixed values.
    let mut w = world();
    let out = run(
        &mut w.view,
        None,
        &compile(&query(json!({
            "where": "prox >= 0.99",
            "sample_matched": {"seeds": 7, "seed": 3},
            "group_by": ["year(date)"],
            "agg": {"n": "count()", "mn": "matched(count())", "mm": "matched(mean(r))", "ms": "matched_sd(mean(r))"},
        })))
        .unwrap(),
    )
    .unwrap();
    let at = |name: &str| {
        let k = out.columns.iter().position(|c| c == name).unwrap();
        out.rows[0][k].as_f64().unwrap()
    };
    assert_eq!(out.rows.len(), 1);
    assert_eq!((at("n"), at("mn")), (228.0, 228.0));
    assert_eq!(at("mm"), 0.0006624442493664177);
    assert_eq!(at("ms"), 0.0012110337544195288);
}

#[test]
fn matched_sample_strata_are_refused_when_they_do_not_fit() {
    let refused = |sample: Value, group_by: Value, agg: Value| {
        compile(&query(
            json!({"sample_matched": sample, "group_by": group_by, "agg": agg}),
        ))
        .err()
        .unwrap()
        .code
    };
    let matched = json!({"m": "matched(mean(r))"});
    // stratum(i) needs the ith key of `by`.
    assert_eq!(
        refused(json!({}), json!(["stratum(1)"]), matched.clone()),
        "QQL_INVALID_GROUP_BY"
    );
    assert_eq!(
        refused(
            json!({"by": ["bucket(prox, 3)"]}),
            json!(["stratum(2)"]),
            matched.clone()
        ),
        "QQL_INVALID_GROUP_BY"
    );
    // The keys of the day (year, month, date, code) are not strata, and 3 keys are too many.
    assert_eq!(
        refused(json!({"by": ["year(date)"]}), json!([]), matched.clone()),
        "QQL_INVALID_GROUP_BY"
    );
    assert_eq!(
        refused(
            json!({"by": ["bucket(prox, 2)", "bucket(prox, 3)", "bucket(prox, 4)"]}),
            json!([]),
            matched.clone()
        ),
        "QQL_INVALID_QUERY"
    );
    // The pool's and the daily excess's baselines are not stratified.
    assert_eq!(
        refused(
            json!({"by": ["bucket(prox, 3)"]}),
            json!([]),
            json!({"p": "pool(mean(r))"})
        ),
        "QQL_INVALID_QUERY"
    );
}

#[test]
fn matched_samples_are_refused_without_their_parts() {
    let refused = |extra: Value| compile(&query(extra)).err().unwrap().code;
    assert_eq!(
        refused(json!({"group_by": ["year(date)"], "agg": {"m": "matched(mean(r))"}})),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(
        refused(json!({"sample_matched": {}, "group_by": ["year(date)"], "agg": {"m": "mean(r)"}})),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(
        refused(
            json!({"sample_matched": {}, "group_by": ["bucket(prox, 3)"], "agg": {"m": "matched(mean(r))"}})
        ),
        "QQL_INVALID_GROUP_BY"
    );
    assert_eq!(
        refused(
            json!({"sample_matched": {"pool": "fwd_return(3) > 0"}, "agg": {"m": "matched(mean(r))"}})
        ),
        "QQL_LOOKAHEAD"
    );
    assert_eq!(
        refused(json!({"sample_matched": {}, "agg": {"m": "matched(matched(mean(r)))"}})),
        "QQL_INVALID_EXPRESSION"
    );
}

#[test]
fn tables_are_the_searches_of_their_own() {
    let mut w = world();
    let base = json!({
        "let": {"prox": "s.adj_close / rolling_max(s.adj_close, 5)", "rk": "rank(pct_change(s.adj_close, 3))"},
        "group_by": ["year(date)"],
        "agg": {"n": "count()", "m": "mean(r)"},
    });
    let sets = [
        json!({"name": "buckets", "group_by": ["bucket(rk, 3)"], "agg": {"q": "daily_mean(r)", "n": "count()"}, "order_by": ["q desc"]}),
        json!({"name": "ic", "agg": {"ic": "rank_corr(prox, r)", "t": "t_nonoverlap(rank_corr(prox, r), 3)"}}),
        json!({"name": "few", "group_by": ["date"], "agg": {"n": "count()"}, "limit": 3}),
    ];
    let mut q = query(base.clone());
    q["tables"] = json!(sets);
    let search = compile(&q).unwrap();
    let all = run(&mut w.view, None, &search).unwrap();
    let alone = run(&mut w.view, None, &compile(&query(base)).unwrap()).unwrap();
    assert_eq!(
        (&all.columns, &all.rows, all.total_rows),
        (&alone.columns, &alone.rows, alone.total_rows)
    );
    assert_eq!(all.tables.len(), 3);
    for (table, set) in all.tables.iter().zip(&sets) {
        let mut one = query(json!({
            "let": {"prox": "s.adj_close / rolling_max(s.adj_close, 5)", "rk": "rank(pct_change(s.adj_close, 3))"},
        }));
        for field in ["group_by", "agg", "order_by", "limit"] {
            if let Some(v) = set.get(field) {
                one[field] = v.clone();
            } else if field == "limit" {
                one.as_object_mut().unwrap().remove("limit");
            }
        }
        let out = run(&mut w.view, None, &compile(&one).unwrap()).unwrap();
        assert_eq!(table.name, set["name"]);
        assert_eq!(
            (
                &table.columns,
                &table.rows,
                table.total_groups,
                table.truncated
            ),
            (&out.columns, &out.rows, out.total_groups, out.truncated),
            "{}",
            table.name
        );
    }
    assert!(all.tables[2].truncated);
    // The ids of queries without the parts added later do not change.
    let plain = compile(&query(
        json!({"group_by": ["year(date)"], "agg": {"n": "count()"}}),
    ))
    .unwrap();
    for absent in ["exits", "sample_matched", "tables"] {
        assert!(plain.canonical.get(absent).is_none(), "{absent}");
    }
    let refused = |extra: Value| compile(&query(extra)).err().unwrap().code;
    assert_eq!(
        refused(json!({"tables": [{"name": "x", "agg": {"n": "count()"}}]})),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(
        refused(
            json!({"agg": {"n": "count()"}, "tables": [{"name": "x", "group_by": ["year(date)"]}]})
        ),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(
        refused(
            json!({"agg": {"n": "count()"}, "tables": [{"name": "x", "agg": {"n": "count()"}}, {"name": "x", "agg": {"n": "count()"}}]})
        ),
        "QQL_INVALID_NAME"
    );
}

/// A template's rows and tables: those of the search it returns (`expanded`), and those of
/// the searches written by hand.
#[test]
fn the_feature_template_is_its_searches() {
    let mut w = world();
    let period = json!({"from": "2024-01-15", "to": "2024-04-30"});
    let features = json!({
        "prox": "s.adj_close / rolling_max(s.adj_close, 5)",
        "mom": "pct_change(s.adj_close, 3)",
    });
    let template = json!({
        "kind": "feature", "period": period, "features": features,
        "screen": "s.volume > 0", "horizon": 3, "buckets": 3, "by": ["year(date)"],
    });
    let search = compile(&template).unwrap();
    assert_eq!(search.canonical["kind"], "feature");
    let out = run(&mut w.view, None, &search).unwrap();
    let expanded = out.expanded.clone().expect("the expanded search");
    assert_eq!(expanded["kind"], "search");
    let again = run(&mut w.view, None, &compile(&expanded).unwrap()).unwrap();
    assert_eq!(
        (&out.columns, &out.rows, &out.tables),
        (&again.columns, &again.rows, &again.tables)
    );
    let names: Vec<&str> = out.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        ["ic_by0", "q_mom", "q_mom_by0", "q_prox", "q_prox_by0"]
    );

    let hand = |extra: Value| {
        let mut q = json!({
            "kind": "search", "period": period, "let": features, "where": "s.volume > 0",
            "measure": {"xr": "fwd_excess(3)"},
        });
        for (k, v) in extra.as_object().unwrap() {
            q[k] = v.clone();
        }
        compile(&q).unwrap()
    };
    let ic = run(
        &mut w.view,
        None,
        &hand(json!({"agg": {
            "n": "count()", "days": "days()",
            "ic_mom": "rank_corr(mom, xr)", "t_mom": "t_nonoverlap(rank_corr(mom, xr), 3)",
            "ic_prox": "rank_corr(prox, xr)", "t_prox": "t_nonoverlap(rank_corr(prox, xr), 3)",
        }})),
    )
    .unwrap();
    assert_eq!((&out.columns, &out.rows), (&ic.columns, &ic.rows));
    let q = run(&mut w.view, None, &hand(json!({
        "group_by": ["bucket(prox, 3)"], "agg": {"n": "count()", "q": "daily_mean(xr)"}, "limit": 1000,
    }))).unwrap();
    assert_eq!(
        (&out.tables[3].columns, &out.tables[3].rows),
        (&q.columns, &q.rows)
    );

    // The defaults written or not, one id; the template's id is not its search's.
    let mut defaults = template.clone();
    defaults.as_object_mut().unwrap().remove("buckets");
    let mut five = template.clone();
    five["buckets"] = json!(5);
    assert_eq!(compile(&defaults).unwrap().id, compile(&five).unwrap().id);
    assert_ne!(search.id, compile(&expanded).unwrap().id);
    // A search returns no expanded search.
    assert!(
        run(
            &mut w.view,
            None,
            &compile(&query(json!({"agg": {"n": "count()"}}))).unwrap()
        )
        .unwrap()
        .expanded
        .is_none()
    );

    let refused = |extra: Value| {
        let mut q = template.clone();
        for (k, v) in extra.as_object().unwrap() {
            q[k] = v.clone();
        }
        compile(&q).err().unwrap().code
    };
    assert_eq!(
        refused(json!({"measure": {"r": "fwd_return(3)"}})),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(refused(json!({"features": {}})), "QQL_INVALID_QUERY");
    assert_eq!(
        refused(json!({"features": {"xr": "s.close"}})),
        "QQL_INVALID_NAME"
    );
    assert_eq!(
        refused(json!({"let": {"prox": "s.close"}})),
        "QQL_INVALID_NAME"
    );
    assert_eq!(
        refused(json!({"by": ["year(date)", "month(date)", "year(date)", "date"]})),
        "QQL_INVALID_QUERY"
    );
}

#[test]
fn the_condition_template_is_its_search() {
    let mut w = world();
    let template = json!({
        "kind": "condition",
        "period": {"from": "2024-01-15", "to": "2024-04-30"},
        "screen": "s.volume > 0",
        "condition": "rank(pct_change(s.adj_close, 3)) > 0.5",
        "exits": {"t": {"exit_held": "position.bars_held >= 3", "horizon": 10}},
        "horizons": [3],
        "seeds": 5,
        "pool": true,
        "by": ["year(date)"],
    });
    let search = compile(&template).unwrap();
    assert_eq!(search.canonical["kind"], "condition");
    assert_eq!(search.canonical["exits"]["t"]["lots"], 2);
    let out = run(&mut w.view, None, &search).unwrap();
    let expanded = out.expanded.clone().unwrap();
    assert_eq!(
        expanded["where"],
        "(s.volume > 0) & (rank(pct_change(s.adj_close, 3)) > 0.5)"
    );
    assert_eq!(expanded["sample_matched"]["pool"], "s.volume > 0");
    let again = run(&mut w.view, None, &compile(&expanded).unwrap()).unwrap();
    assert_eq!(
        (&out.columns, &out.rows, &out.tables),
        (&again.columns, &again.rows, &again.tables)
    );
    for column in [
        "n",
        "days",
        "t_mean",
        "t_win",
        "t_random",
        "t_random_p95",
        "r3_t",
        "x3_random_sd",
    ] {
        assert!(
            out.columns.iter().any(|c| c == column),
            "{column}: {:?}",
            out.columns
        );
    }
    assert_eq!(out.tables[0].name, "by0");
    // The exit's mean over the rows is the one of a search written by hand.
    let hand = compile(&json!({
        "kind": "search",
        "period": {"from": "2024-01-15", "to": "2024-04-30"},
        "where": "(s.volume > 0) & (rank(pct_change(s.adj_close, 3)) > 0.5)",
        "exits": {"t": {"exit_held": "position.bars_held >= 3", "horizon": 10}},
        "measure": {"t": "exit_return(t)"},
        "agg": {"n": "count()", "m": "mean(t)"},
    }))
    .unwrap();
    let hand = run(&mut w.view, None, &hand).unwrap();
    let at = |name: &str| out.columns.iter().position(|c| c == name).unwrap();
    let hand_at = |name: &str| hand.columns.iter().position(|c| c == name).unwrap();
    assert_eq!(out.rows[0][at("n")], hand.rows[0][hand_at("n")]);
    assert_eq!(out.rows[0][at("t_mean")], hand.rows[0][hand_at("m")]);
    assert!(out.rows[0][at("t_mean")].as_f64().is_some());

    let refused = |extra: Value, remove: &str| {
        let mut q = template.clone();
        q.as_object_mut().unwrap().remove(remove);
        for (k, v) in extra.as_object().unwrap() {
            q[k] = v.clone();
        }
        compile(&q).err().unwrap().code
    };
    assert_eq!(refused(json!({}), "condition"), "QQL_INVALID_QUERY");
    assert_eq!(
        refused(json!({"horizons": []}), "exits"),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(refused(json!({"seeds": 1}), ""), "QQL_INVALID_QUERY");
    assert_eq!(
        refused(
            json!({"exits": {"r3": {"exit_held": "position.bars_held >= 3", "horizon": 10}}}),
            ""
        ),
        "QQL_INVALID_NAME"
    );
}

/// `pool(a)` and `daily_excess(x)`: the pool's aggregation on the days with rows, and the
/// day's mean less the pool's; `t_nonoverlap` counts days by the calendar of decision days
/// (a day without rows has no value).
#[test]
fn the_pool_is_the_days_whole_pool() {
    let mut w = world();
    let signal = "rank(pct_change(s.adj_close, 3)) > 0.8";
    let per_day = |q: Value, w: &mut World| -> BTreeMap<String, Vec<Value>> {
        let out = run(&mut w.view, None, &compile(&q).unwrap()).unwrap();
        out.rows
            .into_iter()
            .map(|r| (r[0].as_str().unwrap().to_owned(), r[1..].to_vec()))
            .collect()
    };
    let pooled = per_day(
        query(json!({
            "where": signal, "sample_matched": {"pool": "prox > 0.9"},
            "group_by": ["date"],
            "agg": {"a": "daily_mean(r)", "pc": "pool(count())", "pm": "pool(daily_mean(r))", "xe": "daily_excess(r)"},
        })),
        &mut w,
    );
    let pool = per_day(
        query(
            json!({"where": "prox > 0.9", "group_by": ["date"], "agg": {"n": "count()", "m": "daily_mean(r)"}}),
        ),
        &mut w,
    );
    assert!(
        pooled.len() > 20 && pooled.len() < pool.len() + 1,
        "{} {}",
        pooled.len(),
        pool.len()
    );
    let mut excess = Vec::new();
    for (date, v) in &pooled {
        // Columns by name order: a, pc, pm, xe.
        let (a, pc, pm, xe) = (&v[0], &v[1], &v[2], &v[3]);
        match pool.get(date) {
            Some(p) => {
                // Columns by name order: m, n.
                assert_eq!(pc.as_f64(), p[1].as_f64(), "{date}");
                assert_eq!(pm, &p[0], "{date}");
                match (a.as_f64(), pm.as_f64()) {
                    (Some(a), Some(m)) => {
                        assert!((xe.as_f64().unwrap() - (a - m)).abs() < 1e-15, "{date}");
                        excess.push((session_index(&w, date), a - m));
                    }
                    _ => assert!(xe.is_null(), "{date}"),
                }
            }
            None => {
                assert_eq!(pc.as_f64(), Some(0.0), "{date}");
                assert!(xe.is_null());
            }
        }
    }
    // Over the period: the mean of the daily excess and its t on non-overlapping days.
    let all = run(
        &mut w.view,
        None,
        &compile(&query(json!({
            "where": signal, "sample_matched": {"pool": "prox > 0.9"},
            "agg": {"xe": "daily_excess(r)", "te": "t_nonoverlap(daily_excess(r), 3)"},
        })))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(all.columns, ["te", "xe"]);
    let mean = excess.iter().map(|(_, v)| v).sum::<f64>() / excess.len() as f64;
    assert!((all.rows[0][1].as_f64().unwrap() - mean).abs() < 1e-12);
    let first = excess[0].0;
    let mut ts = Vec::new();
    for o in 0..3 {
        let x: Vec<f64> = excess
            .iter()
            .filter(|(s, _)| (s - first) % 3 == o)
            .map(|(_, v)| *v)
            .collect();
        let n = x.len() as f64;
        let m = x.iter().sum::<f64>() / n;
        let sd = (x.iter().map(|v| (v - m).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
        ts.push(m / sd * n.sqrt());
    }
    let t = ts.iter().sum::<f64>() / 3.0;
    assert!(
        (all.rows[0][0].as_f64().unwrap() - t).abs() < 1e-12,
        "{} {t}",
        all.rows[0][0]
    );

    let refused = |agg: Value| {
        compile(&query(
            json!({"where": signal, "sample_matched": {}, "agg": agg}),
        ))
        .err()
        .unwrap()
        .code
    };
    assert_eq!(
        refused(json!({"x": "matched(pool(count()))"})),
        "QQL_INVALID_EXPRESSION"
    );
    assert_eq!(
        refused(json!({"x": "pool(daily_excess(r))"})),
        "QQL_INVALID_EXPRESSION"
    );
    assert_eq!(
        compile(&query(
            json!({"where": signal, "agg": {"x": "daily_excess(r)"}})
        ))
        .err()
        .unwrap()
        .code,
        "QQL_INVALID_QUERY"
    );
}

/// `qrp_qql::run` with the measures both with the rows and in a pass of their own, and the
/// `median`s' and `quantile`s' values both in their groups and once for all the tables: the
/// same output (or the same refusal) every way.
fn run(
    view: &mut View,
    settings: Option<&qrp_dsl::Settings>,
    search: &qrp_qql::Search,
) -> Result<qrp_qql::Output, qrp_qql::QqlError> {
    use qrp_qql::{Passes, Share};
    let one = qrp_qql::run_with(view, settings, search, Passes::One, Share::Never);
    let two = qrp_qql::run_with(view, settings, search, Passes::Two, Share::Never);
    assert_eq!(one, two, "the measures in a pass of their own");
    let shared = qrp_qql::run_with(view, settings, search, Passes::One, Share::Always);
    assert_eq!(one, shared, "the values once for all the tables");
    let both = qrp_qql::run_with(view, settings, search, Passes::Two, Share::Always);
    assert_eq!(one, both, "both");
    one
}

/// `having` keeps the groups whose aggregations meet it, before `order_by` and `limit`,
/// in the query's own table and in `tables`.
#[test]
fn having_keeps_the_groups_whose_aggregations_meet_it() {
    let mut w = world();
    let base = json!({
        "group_by": ["code", "month(date)"],
        "agg": {"n": "count()", "r": "mean(r)"},
        "order_by": ["r desc"],
    });
    let all = run(&mut w.view, None, &compile(&query(base.clone())).unwrap()).unwrap();
    let mut with = base.clone();
    with["having"] = json!("n >= 15 & r > 0");
    with["limit"] = json!(5);
    with["tables"] = json!([{"name": "t", "group_by": ["code"], "agg": {"n": "count()", "r": "mean(r)"},
                              "having": "!(r > 0)"}]);
    let search = compile(&query(with)).unwrap();
    assert_eq!(search.canonical["having"], json!("n >= 15 & r > 0"));
    let out = run(&mut w.view, None, &search).unwrap();
    let kept: Vec<&Vec<Value>> = all
        .rows
        .iter()
        .filter(|row| row[2].as_u64().unwrap() >= 15 && row[3].as_f64().is_some_and(|r| r > 0.0))
        .collect();
    assert!(
        kept.len() > 5 && kept.len() < all.rows.len(),
        "{}",
        kept.len()
    );
    assert_eq!(out.total_groups, Some(kept.len()));
    assert!(out.truncated);
    assert_eq!(out.rows.iter().collect::<Vec<_>>(), kept[..5].to_vec());
    // An unknown mean does not meet `!(r > 0)` either.
    let t = &out.tables[0];
    assert!(
        t.rows
            .iter()
            .all(|row| row[2].as_f64().is_some_and(|r| r <= 0.0)),
        "{t:?}"
    );
    // Without having the canonical query has none (the earlier ids stay).
    assert!(
        compile(&query(base))
            .unwrap()
            .canonical
            .get("having")
            .is_none()
    );
    for (extra, code) in [
        (json!({"having": "prox > 1"}), "QQL_INVALID_EXPRESSION"),
        (json!({"having": "n"}), "QQL_TYPE_MISMATCH"),
        (json!({"having": 3}), "QQL_INVALID_QUERY"),
        (json!({"having": " "}), "QQL_INVALID_QUERY"),
        (json!({"having": "mean(r) > 0"}), "QQL_INVALID_EXPRESSION"),
    ] {
        let mut q = json!({"group_by": ["code"], "agg": {"n": "count()"}});
        q["having"] = extra["having"].clone();
        let err = compile(&query(q)).err().unwrap();
        assert_eq!(err.code, code, "{extra} {err}");
    }
    let err = compile(&query(json!({"having": "n > 1"}))).err().unwrap();
    assert_eq!(err.code, "QQL_INVALID_QUERY", "{err}");
}

/// `having` reads the aggregations' values by the names they were given: an aggregation written
/// in it is refused with the `agg` entry and the `having` that say the same, and that pair runs;
/// a name that is not an aggregation keeps the general refusal.
#[test]
fn a_having_that_calculates_an_aggregation_says_how_to_write_it_by_name() {
    let mut w = world();
    let agg = json!({"n": "count()", "r": "mean(r)"});
    let refused = |having: &str| {
        let mut q = json!({"group_by": ["code"], "agg": agg.clone()});
        q["having"] = json!(having);
        compile(&query(q)).err().unwrap()
    };
    let error = refused("max(r) > 0");
    assert_eq!(error.code, "QQL_INVALID_EXPRESSION");
    let said = error.to_string();
    assert!(
        said.contains("having の中では集計 `max(...)` を計算できません"),
        "{said}"
    );
    assert!(
        said.contains(r#"agg に {"max_r": "max(r)"} と足して、having は "max_r > 0""#),
        "{said}"
    );
    // The pair it says runs.
    let mut fixed =
        json!({"group_by": ["code"], "agg": {"n": "count()", "r": "mean(r)", "max_r": "max(r)"}});
    fixed["having"] = json!("max_r > 0");
    run(&mut w.view, None, &compile(&query(fixed)).unwrap()).unwrap();
    // Every aggregation is told so; an argument that is not a name gets a name of its own.
    assert!(
        refused("mean(r) > 0")
            .to_string()
            .contains(r#"{"mean_r": "mean(r)"}"#)
    );
    assert!(
        refused("count() > 3")
            .to_string()
            .contains(r#"{"count_value": "count()"}"#)
    );
    assert!(
        refused("quantile(r, 0.5) > 0")
            .to_string()
            .contains(r#"{"quantile_value": "quantile(r, 0.5)"}"#)
    );
    // Not an aggregation: the general refusal (the names it may be are in `agg`).
    let other = refused("sqrt(r) > 0").to_string();
    assert!(other.contains("`sqrt(...)` は使えません"), "{other}");
    // A having is not an `agg`: inside an `agg` entry the same word is as before.
    assert!(
        compile(&query(
            json!({"group_by": ["code"], "agg": {"x": "mean(max(r))"}})
        ))
        .err()
        .unwrap()
        .to_string()
        .contains("`max(...)` は使えません")
    );
}

/// A `group_by` entry with nothing in its parentheses is told so, with what goes there (the
/// code stays `DSL_EMPTY_EXPRESSION`).
#[test]
fn an_empty_group_by_key_says_what_goes_inside_it() {
    let mut w = world();
    for (key, said) in [
        (
            "key()",
            "key( ) の中が空です。グループにする整数の式を書きます",
        ),
        ("key( )", "key( ) の中が空です"),
        ("regime()", "regime( ) の中が空です。条件式を書きます"),
        (
            "sector()",
            "sector( ) の中が空です。inputs に `input g: sector33`",
        ),
        ("bucket(, 5)", "bucket( , k) の式が空です"),
        ("bucket( , 5, full)", "bucket( , k) の式が空です"),
    ] {
        let error = compile(&query(json!({"group_by": [key], "agg": {"n": "count()"}})))
            .err()
            .unwrap();
        assert_eq!(error.code, "DSL_EMPTY_EXPRESSION", "{key}");
        assert!(error.to_string().contains(said), "{key}: {error}");
    }
    // The example of `key` runs (its x is a name of `let` or `inputs`; here `prox`).
    let search = compile(&query(json!({
        "group_by": ["key(digital_score(prox, 0.99, 10))"],
        "agg": {"n": "count()"},
    })))
    .unwrap();
    run(&mut w.view, None, &search).unwrap();
}

/// `codes` and `dates` keep the rows of those instruments and decision days, as `where`
/// does: the expressions (a cross-sectional rank included) are those of every instrument.
#[test]
fn codes_and_dates_keep_those_rows() {
    let mut w = world();
    let base = json!({
        "let": {"rk": "rank(s.close)"},
        "group_by": ["date", "code"],
        "agg": {"n": "count()", "r": "mean(r)", "rk": "mean(rk)"},
    });
    let all = run(&mut w.view, None, &compile(&query(base.clone())).unwrap()).unwrap();
    let dates = [w.sessions[20].to_string(), w.sessions[33].to_string()];
    let mut picked = base.clone();
    picked["codes"] = json!(["1301", "JP_1303", "13050", "1301"]);
    picked["dates"] = json!([dates[1], dates[0]]);
    let search = compile(&query(picked)).unwrap();
    assert_eq!(
        search.canonical["codes"],
        json!(["JP_1301", "JP_1303", "JP_1305"])
    );
    assert_eq!(search.canonical["dates"], json!([dates[0], dates[1]]));
    let out = run(&mut w.view, None, &search).unwrap();
    let codes = [id(CODES[0]), id(CODES[2]), id(CODES[4])];
    let expected: Vec<&Vec<Value>> = all
        .rows
        .iter()
        .filter(|r| dates.contains(&r[0].as_str().unwrap().to_owned()))
        .filter(|r| codes.contains(&r[1].as_str().unwrap().to_owned()))
        .collect();
    assert_eq!(expected.len(), 6);
    assert_eq!(out.rows.iter().collect::<Vec<_>>(), expected);
    assert_eq!(out.total_rows, 6);
    assert!(
        compile(&query(base))
            .unwrap()
            .canonical
            .get("codes")
            .is_none()
    );
    // A letter of a code is matched in either case.
    let lower = compile(&query(
        json!({"codes": ["130a", "jp_130b", "130c0"], "agg": {"n": "count()"}}),
    ))
    .unwrap();
    assert_eq!(
        lower.canonical["codes"],
        json!(["JP_130A", "JP_130B", "JP_130C"])
    );
    // A day in the period that is not a decision day (a closed day).
    let closed = (day("2024-01-15").0..day("2024-04-30").0)
        .map(Date)
        .find(|d| !w.sessions.contains(d))
        .unwrap();
    for (extra, code) in [
        (json!({"codes": ["9999"]}), "QQL_UNKNOWN_CODE"),
        (json!({"codes": ["72"]}), "QQL_INVALID_QUERY"),
        (json!({"codes": []}), "QQL_INVALID_QUERY"),
        (json!({"dates": ["2023-01-04"]}), "QQL_INVALID_QUERY"),
        (json!({"dates": "2024-02-01"}), "QQL_INVALID_QUERY"),
        (json!({"dates": [closed.to_string()]}), "QQL_UNKNOWN_DATE"),
    ] {
        let mut q = extra.clone();
        q["agg"] = json!({"n": "count()"});
        let err = match compile(&query(q)) {
            Ok(search) => run(&mut w.view, None, &search).err().unwrap(),
            Err(err) => err,
        };
        assert_eq!(err.code, code, "{extra} {err}");
    }
}

/// `sector(g)` groups the rows by the 33-sector code of the `sector33` input `g`: the same
/// rows and values as the instruments' groups taken together by their sector.
#[test]
fn sector_groups_the_rows_by_the_instruments_sector() {
    let mut w = world();
    let inputs = "input primary s: equity_bar\ninput g: sector33";
    let by_code = json!({"inputs": inputs, "group_by": ["code"], "agg": {"n": "count()", "k": "known(r)", "r": "mean(r)"}});
    let codes = run(&mut w.view, None, &compile(&query(by_code)).unwrap()).unwrap();
    // Per sector: the rows, the rows where r is known and the sum of r.
    let mut expected: BTreeMap<&str, (u64, f64, f64)> = BTreeMap::new();
    for row in &codes.rows {
        let k = CODES
            .iter()
            .position(|c| id(c) == row[0].as_str().unwrap())
            .unwrap();
        let n = row[2].as_u64().unwrap();
        let sector = if k % 2 == 0 { "0050" } else { "0100" };
        let e = expected.entry(sector).or_default();
        let known = row[1].as_f64().unwrap();
        e.0 += n;
        e.1 += known;
        e.2 += known * row[3].as_f64().unwrap();
    }
    let by_sector = json!({"inputs": inputs, "group_by": ["sector(g)"], "agg": {"n": "count()", "r": "mean(r)"}});
    let search = compile(&query(by_sector)).unwrap();
    let out = run(&mut w.view, None, &search).unwrap();
    assert_eq!(out.columns, ["sector(g)", "n", "r"]);
    let got: Vec<(&str, u64)> = out
        .rows
        .iter()
        .map(|r| (r[0].as_str().unwrap(), r[1].as_u64().unwrap()))
        .collect();
    let want: Vec<(&str, u64)> = expected.iter().map(|(s, e)| (*s, e.0)).collect();
    assert_eq!(got, want);
    for row in &out.rows {
        let (_, known, sum) = expected[row[0].as_str().unwrap()];
        assert!((row[2].as_f64().unwrap() - sum / known).abs() < 1e-12);
    }
    // With another key, and as a table of its own.
    let two = json!({
        "inputs": inputs,
        "tables": [{"name": "t", "group_by": ["month(date)", "sector(g)"], "agg": {"n": "count()"}}],
        "agg": {"n": "count()"},
    });
    let out = run(&mut w.view, None, &compile(&query(two)).unwrap()).unwrap();
    let t = &out.tables[0];
    assert_eq!(t.rows.len(), 8);
    let total: u64 = t.rows.iter().map(|r| r[2].as_u64().unwrap()).sum();
    assert_eq!(total, want.iter().map(|w| w.1).sum::<u64>());
    for (group_by, code) in [
        (json!(["sector(s.close)"]), "QQL_TYPE_MISMATCH"),
        (json!(["sector(h)"]), "DSL_UNKNOWN_NAME"),
    ] {
        let q = json!({"inputs": inputs, "group_by": group_by, "agg": {"n": "count()"}});
        let err = compile(&query(q)).err().unwrap();
        assert_eq!(err.code, code, "{group_by} {err}");
    }
}

/// `sector(g)` is the code in effect on each day: an instrument that changes sector moves
/// to the new sector's group from that day, and a day whose classification row has no
/// code is in the null group.
#[test]
fn sector_follows_the_classification_in_effect_each_day() {
    // Instrument 1 moves from 0100 to 0050 on session 40; instrument 3 has no code on
    // sessions 60..=62.
    let mut w = world_built(None, |k, t| match (k, t) {
        (3, 60..=62) => None,
        (1, 40..) => Some("0050"),
        _ => Some(if k % 2 == 0 { "0050" } else { "0100" }),
    });
    let inputs = "input primary s: equity_bar\ninput g: sector33";
    let q = json!({
        "inputs": inputs,
        "group_by": ["date", "code", "sector(g)"],
        "agg": {"n": "count()"},
    });
    let out = run(&mut w.view, None, &compile(&query(q)).unwrap()).unwrap();
    let sector_of = |code: &str, t: usize| -> Option<Value> {
        let date = w.sessions[t].to_string();
        out.rows
            .iter()
            .find(|r| r[0] == json!(date) && r[1] == json!(id(code)))
            .map(|r| r[2].clone())
    };
    assert_eq!(sector_of(CODES[1], 39), Some(json!("0100")));
    assert_eq!(sector_of(CODES[1], 40), Some(json!("0050")));
    assert_eq!(sector_of(CODES[1], 70), Some(json!("0050")));
    assert_eq!(sector_of(CODES[3], 59), Some(json!("0100")));
    for t in 60..=62 {
        assert_eq!(sector_of(CODES[3], t), Some(Value::Null), "session {t}");
    }
    assert_eq!(sector_of(CODES[3], 63), Some(json!("0100")));
}

/// More sector codes than the estimate counts for `sector(g)`: refused, not run with too low
/// an estimate.
#[test]
fn more_sector_codes_than_the_estimate_counts_are_refused() {
    const MANY: [&str; 40] = [
        "1000", "1001", "1002", "1003", "1004", "1005", "1006", "1007", "1008", "1009", "1010",
        "1011", "1012", "1013", "1014", "1015", "1016", "1017", "1018", "1019", "1020", "1021",
        "1022", "1023", "1024", "1025", "1026", "1027", "1028", "1029", "1030", "1031", "1032",
        "1033", "1034", "1035", "1036", "1037", "1038", "1039",
    ];
    let mut w = world_built(None, |k, t| Some(MANY[(k * 7 + t) % 40]));
    let q = json!({
        "inputs": "input primary s: equity_bar\ninput g: sector33",
        "group_by": ["sector(g)"],
        "agg": {"n": "count()"},
    });
    let err = run(&mut w.view, None, &compile(&query(q)).unwrap())
        .err()
        .unwrap();
    assert_eq!(err.code, "QQL_INTERNAL", "{err}");
    // The message names how many codes there were and which.
    assert!(err.message.contains("40種類"), "{err}");
    assert!(
        err.message.contains("1000, 1001") && err.message.contains("1039"),
        "{err}"
    );
}

/// A `let` of a group's value stands alone: each instrument reads its sector's value, as
/// when the value is joined with one of its own.
#[test]
fn a_group_value_in_let_is_read_by_each_instrument() {
    let mut w = world();
    let inputs = "input primary s: equity_bar\ninput g: sector33";
    let alone = "group_mean(pct_change(s.adj_close, 5), g)";
    let joined = "group_mean(pct_change(s.adj_close, 5), g) + 0 * pct_change(s.adj_close, 5)";
    let out = |sec: &str, w: &mut World| {
        let q = json!({
            "inputs": inputs,
            "let": {"sec": sec},
            "where": "sec > -1",
            "group_by": ["bucket(sec, 3)"],
            "agg": {"n": "count()", "r": "mean(r)", "m": "mean(sec)"},
        });
        run(&mut w.view, None, &compile(&query(q)).unwrap()).unwrap()
    };
    let a = out(alone, &mut w);
    let b = out(joined, &mut w);
    assert_eq!(a.rows, b.rows);
    assert!(a.rows.len() >= 2, "{:?}", a.rows);
}

/// `fwd_min_return(h)`, `fwd_min_vs_close(h)` and `open_gap()` by hand: the lowest adjusted
/// low of sessions t + 1..=t + h over the adjusted open of t + 1 and over the adjusted
/// close of t, and the adjusted open of t + 1 over the adjusted close of t.
#[test]
fn forward_min_and_the_open_gap_are_the_worst_low_and_the_gap_to_the_signal_close() {
    let mut w = world_with(Some(DELISTED));
    let search = compile(&query(json!({
        "measure": {"a3": "fwd_min_return(3)", "a7": "fwd_min_return(7)",
                    "b3": "fwd_min_vs_close(3)", "b7": "fwd_min_vs_close(7)",
                    "g": "open_gap()"},
        "group_by": ["date", "code"],
        "agg": {"a3": "mean(a3)", "a7": "mean(a7)", "b3": "mean(b3)", "b7": "mean(b7)", "g": "mean(g)"},
    })))
    .unwrap();
    let out = run(&mut w.view, None, &search).unwrap();
    assert_eq!(
        out.columns,
        vec!["date", "code", "a3", "a7", "b3", "b7", "g"]
    );
    let (mut known, mut nulls) = (0, 0);
    for row in &out.rows {
        let t = session_index(&w, row[0].as_str().unwrap());
        let k = CODES.iter().position(|c| id(c) == row[1]).unwrap();
        let rows = &w.rows[k];
        let cumulative = |s: usize| -> f64 {
            rows[..=s]
                .iter()
                .map(|r| r.map_or(1.0, |(_, _, f)| f))
                .product()
        };
        let adjusted = |s: usize| {
            rows.get(s)
                .copied()
                .flatten()
                .map(|(o, c, _)| (o / cumulative(s), c / cumulative(s)))
        };
        for (c, h) in [(2, 3), (3, 7), (4, 3), (5, 7)] {
            let from_close = c >= 4;
            // The low is the lower of the open and the close in this world; a session with
            // a close but no high is a row of the world's `rows` for no one, so skip those.
            let expected = (|| {
                if t + h >= rows.len() || (t + 1..=t + h).contains(&HIGH_NULL.1) && k == HIGH_NULL.0
                {
                    return None;
                }
                rows[t + h..].iter().any(Option::is_some).then_some(())?;
                let (open, _) = adjusted(t + 1)?;
                let base = if from_close { adjusted(t)?.1 } else { open };
                let low = (t + 1..=t + h)
                    .filter_map(adjusted)
                    .map(|(o, c)| o.min(c))
                    .fold(f64::INFINITY, f64::min);
                Some(low / base - 1.0)
            })();
            match expected {
                Some(m) => {
                    assert!(
                        (row[c].as_f64().unwrap() - m).abs() < 1e-12,
                        "{row:?} {h} {m}"
                    );
                    known += 1;
                }
                None if (t + 1..=t + h).contains(&HIGH_NULL.1) && k == HIGH_NULL.0 => {}
                None => {
                    assert!(row[c].is_null(), "{row:?} {h}");
                    nulls += 1;
                }
            }
        }
        let gap = (|| Some(adjusted(t + 1)?.0 / adjusted(t)?.1 - 1.0))();
        match gap {
            Some(g) => assert!((row[6].as_f64().unwrap() - g).abs() < 1e-12, "{row:?} {g}"),
            None if (k, t + 1) == HIGH_NULL || (k, t) == HIGH_NULL => {}
            None => assert!(row[6].is_null(), "{row:?}"),
        }
    }
    assert!(known > 1000 && nulls > 10, "{known} {nulls}");
    // Refused outside `agg` like the other measures.
    for extra in [
        json!({"let": {"x": "fwd_min_return(5)"}}),
        json!({"where": "open_gap() > 0"}),
        json!({"where": "fwd_min_vs_close(3) < 0"}),
    ] {
        assert_eq!(compile(&query(extra)).err().unwrap().code, "QQL_LOOKAHEAD");
    }
    // The same with one month per window.
    w.view.set_window_bytes(1);
    assert_eq!(run(&mut w.view, None, &search).unwrap(), out);
}

#[test]
fn entry_risk_adds_the_worst_low_and_the_gap_columns_to_the_condition_template() {
    let mut w = world();
    let template = json!({
        "kind": "condition",
        "period": {"from": "2024-01-15", "to": "2024-04-30"},
        "condition": "rank(pct_change(s.adj_close, 3)) > 0.5",
        "horizons": [3, 5],
        "seeds": 3,
    });
    let plain = compile(&template).unwrap();
    let mut asked_template = template.clone();
    asked_template["entry_risk"] = json!(true);
    let asked = compile(&asked_template).unwrap();
    // Absent unless asked: the id of a query without it stays as it was.
    assert!(plain.canonical.get("entry_risk").is_none());
    assert_eq!(asked.canonical["entry_risk"], json!(true));
    assert_ne!(plain.id, asked.id);
    let out = run(&mut w.view, None, &asked).unwrap();
    for column in [
        "lo3_mean",
        "lo5_median",
        "lc3_win",
        "lc5_random",
        "gap_mean",
        "gap_n",
    ] {
        assert!(
            out.columns.iter().any(|c| c == column),
            "{column}: {:?}",
            out.columns
        );
    }
    // The columns of the query without it are the same values.
    let before = run(&mut w.view, None, &plain).unwrap();
    let at =
        |out: &qrp_qql::Output, name: &str| out.columns.iter().position(|c| c == name).unwrap();
    assert_eq!(
        before.rows[0][at(&before, "r3_mean")],
        out.rows[0][at(&out, "r3_mean")]
    );
    // A worst low from the open is never above 0 (the open is a price of the window) except
    // where the lows are all above it, so the mean is at most the mean gap-free return.
    let lo = out.rows[0][at(&out, "lo3_mean")].as_f64().unwrap();
    assert!(lo <= 0.05 && lo > -1.0, "{lo}");
    let mut bad = template.clone();
    bad["entry_risk"] = json!(true);
    bad.as_object_mut().unwrap().remove("horizons");
    bad["exits"] = json!({"t": {"exit_held": "position.bars_held >= 3", "horizon": 10}});
    assert_eq!(compile(&bad).err().unwrap().code, "QQL_INVALID_QUERY");
    bad = template.clone();
    bad["entry_risk"] = json!("yes");
    assert_eq!(compile(&bad).err().unwrap().code, "QQL_INVALID_QUERY");
}

/// [`world`] with the JPX pages fetched on the last session: instrument 1 (1302) delisted on
/// session 60, decided on session 40, for a reason; the list was fetched on the last day.
fn world_with_delisting() -> World {
    use qrp_data::{Delisted, Designation, Supervision};
    let mut w = world();
    let (decided_on, delisted_on, fetched) =
        (w.sessions[40], w.sessions[60], *w.sessions.last().unwrap());
    let plane = DataPlane::new(w._root.path());
    let mut ingest = plane.ingest().unwrap();
    let sessions = w.sessions.clone();
    let next = move |d: Date| *sessions.iter().find(|s| **s > d).unwrap_or(&Date(d.0 + 1));
    ingest
        .add_delisting(
            fetched,
            Some(&[Delisted {
                date: delisted_on,
                name: "x".into(),
                code: "1302".into(),
                market: "プライム".into(),
                reason: "上場維持基準への不適合".into(),
            }]),
            Some(&[Supervision {
                date: decided_on,
                name: "x".into(),
                code: "1302".into(),
                market: "プライム".into(),
                released: None,
                designation: Designation::DelistingDecided,
                note: String::new(),
            }]),
            &next,
        )
        .unwrap();
    ingest.publish().unwrap();
    w.view = plane.open_view().unwrap();
    w
}

#[test]
fn the_delisting_measures_look_ahead_to_the_notice_and_leave_the_others_unknown() {
    let mut w = world_with_delisting();
    let search = compile(&json!({
        "kind": "search",
        "period": {"from": "2024-02-05", "to": "2024-04-15"},
        "measure": {
            "d": "delisting_days()", "c": "delisting_calendar_days()",
            "w": "delisted_within(5)", "a": "announced_before()", "rs": "delisting_reason()",
            "w30": "delisted_within(30)",
        },
        "group_by": ["date", "code"],
        "agg": {"d": "mean(d)", "c": "mean(c)", "w": "mean(w)", "a": "mean(a)", "rs": "mean(rs)", "w30": "mean(w30)"},
        "limit": 1000,
    }))
    .unwrap();
    let out = run(&mut w.view, None, &search).unwrap();
    assert_eq!(
        out.delisting_reasons,
        vec!["上場維持基準への不適合".to_owned()]
    );
    let col = |name: &str| out.columns.iter().position(|c| c == name).unwrap();
    let (date, code) = (col("date"), col("code"));
    let at = |day: usize, c: &str, k: &str| -> Option<f64> {
        let want = w.sessions[day].to_string();
        out.rows
            .iter()
            .find(|r| r[date] == json!(want) && r[code].as_str().is_some_and(|x| x.ends_with(c)))
            .and_then(|r| r[col(k)].as_f64())
    };
    let delisted = w.sessions[60];
    for day in [30usize, 40, 50, 55] {
        let sessions_left = (60 - day) as f64;
        assert_eq!(at(day, "1302", "d"), Some(sessions_left), "day {day}");
        assert_eq!(
            at(day, "1302", "c"),
            Some(f64::from(delisted.0 - w.sessions[day].0)),
            "day {day}"
        );
        assert_eq!(at(day, "1302", "rs"), Some(0.0));
        // Looking ahead needs no notice yet: the day before the notice is usable counts too.
        assert_eq!(
            at(day, "1302", "a"),
            Some(f64::from(u8::from(day >= 40))),
            "day {day}"
        );
        assert_eq!(
            at(day, "1302", "w"),
            Some(f64::from(u8::from(sessions_left <= 5.0))),
            "day {day}"
        );
        assert_eq!(
            at(day, "1302", "w30"),
            Some(f64::from(u8::from(sessions_left <= 30.0))),
            "day {day}"
        );
        // An instrument with no notice has nothing for the delisting day, and the list says
        // it did not delist within 5 sessions.
        assert_eq!(at(day, "1301", "d"), None);
        assert_eq!(at(day, "1301", "a"), None);
        assert_eq!(at(day, "1301", "w"), Some(0.0));
    }
}

#[test]
fn delisted_within_is_unknown_without_a_fetch_of_the_list_and_the_measures_stay_out_of_where() {
    let mut w = world();
    let search = compile(&json!({
        "kind": "search",
        "period": {"from": "2024-02-05", "to": "2024-02-09"},
        "measure": {"w": "delisted_within(5)", "d": "delisting_days()"},
        "group_by": ["date", "code"],
        "agg": {"w": "mean(w)", "d": "mean(d)"},
        "limit": 1000,
    }))
    .unwrap();
    let out = run(&mut w.view, None, &search).unwrap();
    assert!(
        out.rows.iter().all(|r| r[2].is_null() && r[3].is_null()),
        "{:?}",
        out.rows
    );
    assert!(out.delisting_reasons.is_empty());
    // Looking ahead: only `measure` may name them.
    let error = compile(&json!({
        "kind": "search",
        "period": {"from": "2024-02-05", "to": "2024-02-09"},
        "where": "delisting_days() > 0",
        "agg": {"n": "count()"},
    }))
    .err()
    .expect("refused");
    assert_eq!(error.code, "QQL_LOOKAHEAD", "{error:?}");
}

#[test]
fn in_budget_drops_an_instrument_from_the_day_its_delisting_notice_is_usable() {
    // 1302 is decided on session 40 (usable from session 41); `all` keeps it, and so does
    // `in_budget` up to the decision of session 40.
    let mut w = world_with_delisting();
    let settings = Settings {
        target_gross_budget_jpy: 100_000_000,
        minimum_purchasable_lots: 1,
    };
    let rows_of = |w: &mut World, universe: &str| -> Vec<usize> {
        let search = compile(&json!({
            "kind": "search",
            "period": {"from": "2024-02-05", "to": "2024-04-15"},
            "universe": universe,
            "let": {"c": "s.close"},
            "limit": 1000,
        }))
        .unwrap();
        let out = run(&mut w.view, Some(&settings), &search).unwrap();
        let col = |name: &str| out.columns.iter().position(|c| c == name).unwrap();
        let (date, code) = (col("date"), col("code"));
        let days: Vec<String> = w.sessions.iter().map(|d| d.to_string()).collect();
        out.rows
            .iter()
            .filter(|r| r[code].as_str().is_some_and(|x| x.ends_with("1302")))
            .filter_map(|r| days.iter().position(|d| r[date] == json!(d)))
            .collect()
    };
    let all = rows_of(&mut w, "all");
    let in_budget = rows_of(&mut w, "in_budget");
    assert!(all.contains(&41) && all.contains(&55), "{all:?}");
    assert!(in_budget.contains(&40), "{in_budget:?}");
    assert!(
        !in_budget.iter().any(|&d| d >= 41),
        "banned from the decision of session 41: {in_budget:?}"
    );
}

/// `weekday(date)` is the decision day's weekday and `weekday(fill_date)` the next observed
/// market day's (Friday fills on Monday); after the calendar's last day the fill is unknown.
#[test]
fn group_by_the_weekday_of_the_decision_and_of_the_fill() {
    let mut w = world();
    let search = compile(&query(json!({
        "group_by": ["weekday(date)", "weekday(fill_date)"],
        "agg": {"n": "count()"},
    })))
    .unwrap();
    let out = run(&mut w.view, None, &search).unwrap();
    assert_eq!(
        out.columns,
        vec!["weekday(date)", "weekday(fill_date)", "n"]
    );
    let pairs: Vec<(Value, Value)> = out
        .rows
        .iter()
        .map(|r| (r[0].clone(), r[1].clone()))
        .collect();
    let expected = [
        (json!(1), json!(2)),
        (json!(2), json!(3)),
        (json!(2), Value::Null),
        (json!(3), json!(4)),
        (json!(4), json!(5)),
        (json!(5), json!(1)),
    ];
    for pair in &expected {
        assert!(pairs.contains(pair), "{pair:?} in {pairs:?}");
    }
    assert_eq!(pairs.len(), expected.len(), "{pairs:?}");
    // The last day (a Tuesday) is the only decision without a fill day.
    let last = out.rows.iter().find(|r| r[1].is_null()).unwrap();
    assert_eq!(last[0], json!(2));
}

/// `key(x)` groups by the integer value of a number: the same groups as the equal
/// `regime`, with the value itself as the key; a value that is not an integer, and an unknown
/// one, is the null group (docs/spec/qql.md §2.4).
#[test]
fn group_by_the_integer_value_of_an_expression() {
    let mut w = world();
    let mut by = |key: &str| {
        let search = compile(&query(json!({
            "group_by": [key],
            "agg": {"n": "count()"},
        })))
        .unwrap();
        let out = run(&mut w.view, None, &search).unwrap();
        out.rows
            .iter()
            .map(|r| (r[0].clone(), r[1].as_u64().unwrap()))
            .collect::<Vec<_>>()
    };
    let regime = by("regime(prox >= 0.99)");
    let count = |rows: &[(Value, u64)], key: Value| {
        rows.iter().find(|(k, _)| *k == key).map_or(0, |(_, n)| *n)
    };
    let keyed = by("key(digital_score(prox, 0.99, 10))");
    assert!(count(&regime, json!(true)) > 0 && count(&regime, json!(false)) > 0);
    assert_eq!(count(&keyed, json!(1)), count(&regime, json!(true)));
    assert_eq!(count(&keyed, json!(0)), count(&regime, json!(false)));
    assert_eq!(count(&keyed, Value::Null), count(&regime, Value::Null));
    // A value that is not an integer is the null group, whatever it is.
    let fractional = by("key(prox + 0.37)");
    assert_eq!(fractional.len(), 1, "{fractional:?}");
    assert_eq!(fractional[0].0, Value::Null);
    // Like the other keys of the decision, a measure cannot be the key.
    let err = compile(&query(
        json!({"group_by": ["key(r)"], "agg": {"n": "count()"}}),
    ))
    .err()
    .unwrap();
    assert_eq!(err.code, "QQL_LOOKAHEAD");
}

/// `segment(n)` numbers the n-session blocks of the calendar from its first session, whatever
/// the period (docs/spec/qql.md §2.4).
#[test]
fn group_by_the_segment_of_the_calendar() {
    let mut w = world();
    let sessions = w.sessions.clone();
    let mut by = |period: Value| {
        let search = compile(&query(json!({
            "period": period,
            "group_by": ["segment(5)"],
            "agg": {"d": "days()"},
        })))
        .unwrap();
        let out = run(&mut w.view, None, &search).unwrap();
        out.rows
            .iter()
            .map(|r| (r[0].as_u64().unwrap(), r[1].as_u64().unwrap()))
            .collect::<Vec<_>>()
    };
    let all = by(json!({"from": "2024-01-15", "to": "2024-04-30"}));
    let expected = |lo: &str, hi: &str| {
        let (lo, hi) = (day(lo), day(hi));
        let mut out: Vec<(u64, u64)> = Vec::new();
        for (i, d) in sessions.iter().enumerate() {
            if *d < lo || *d > hi {
                continue;
            }
            let segment = (i / 5) as u64;
            match out.last_mut() {
                Some(last) if last.0 == segment => last.1 += 1,
                _ => out.push((segment, 1)),
            }
        }
        out
    };
    let mut sorted = all.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, expected("2024-01-15", "2024-04-30"));
    // A later start gives the same numbers to the same days.
    let later = by(json!({"from": "2024-02-14", "to": "2024-04-30"}));
    let mut later_sorted = later.clone();
    later_sorted.sort_unstable();
    assert_eq!(later_sorted, expected("2024-02-14", "2024-04-30"));
    for (segment, _) in &later {
        assert!(all.iter().any(|(s, _)| s == segment));
    }
}

/// `part(DATE)` splits the decision days into the learning part (before the date) and the
/// evaluation part, and the result says how many combinations were tried and how the
/// learning part's order holds in the evaluation part.
#[test]
fn group_by_the_part_of_a_split_and_count_the_tries() {
    let mut w = world();
    let search = compile(&query(json!({
        "period": {"from": "2024-01-15", "to": "2024-04-30"},
        "group_by": ["part(2024-03-01)", "weekday(date)"],
        "agg": {"d": "days()"},
        "order_by": ["part(2024-03-01)", "weekday(date)"],
    })))
    .unwrap();
    let out = run(&mut w.view, None, &search).unwrap();
    let cut = day("2024-03-01");
    for row in &out.rows {
        assert!(row[0] == "learn" || row[0] == "test");
    }
    let days = |part: &str| -> u64 {
        out.rows
            .iter()
            .filter(|r| r[0] == part)
            .map(|r| r[2].as_u64().unwrap())
            .sum()
    };
    let expected = |learn: bool| {
        w.sessions
            .iter()
            .filter(|d| {
                **d >= day("2024-01-15") && **d <= day("2024-04-30") && (**d >= cut) != learn
            })
            .count() as u64
    };
    assert_eq!(days("learn"), expected(true));
    assert_eq!(days("test"), expected(false));
    assert_eq!(out.tried, Some(5));
    let split = out.split.as_ref().unwrap();
    assert_eq!(split["combinations_in_both_parts"], 5);
    // A search without the key carries neither.
    let plain = compile(&query(json!({
        "period": {"from": "2024-01-15", "to": "2024-04-30"},
        "group_by": ["weekday(date)"],
        "agg": {"d": "days()"},
    })))
    .unwrap();
    let out = run(&mut w.view, None, &plain).unwrap();
    assert!(out.tried.is_none() && out.split.is_none());
    assert!(!serde_json::to_string(&out).unwrap().contains("tried"));
}

/// `offset` skips rows (or groups) before the `limit` returned: the pages put together are
/// the whole result, in detail and in groups, and a query without it keeps its id.
#[test]
fn offset_pages_the_rows_and_the_groups() {
    let mut w = world();
    let period = json!({"from": "2024-01-15", "to": "2024-04-30"});
    let mut rows = |extra: Value| {
        let mut q = detail_query(json!({"period": period}));
        if extra.get("group_by").is_some() {
            q = query(json!({"period": period}));
        }
        for (k, v) in extra.as_object().unwrap() {
            q[k] = v.clone();
        }
        let search = compile(&q).unwrap();
        run(&mut w.view, None, &search).unwrap()
    };
    let all = rows(json!({"limit": 10000}));
    assert!(all.rows.len() > 30 && !all.truncated);
    let mut paged = Vec::new();
    let mut offset = 0;
    loop {
        let page = rows(json!({"limit": 30, "offset": offset}));
        paged.extend(page.rows.clone());
        if !page.truncated {
            break;
        }
        offset += 30;
    }
    assert_eq!(paged, all.rows);
    // Groups: the dates, in order, by page.
    let mut groups = |limit: u64, offset: u64| {
        rows(json!({
            "group_by": ["date"], "agg": {"n": "count()"},
            "order_by": ["date"], "limit": limit, "offset": offset,
        }))
    };
    let every = groups(10000, 0);
    let second = groups(10, 10);
    assert_eq!(second.rows, every.rows[10..20].to_vec());
    assert!(second.truncated && second.total_groups == every.total_groups);
    // The id of a query without `offset` is the one it had; with it, another.
    let id = |extra: Value| {
        let mut q = query(json!({"period": period, "group_by": ["date"], "agg": {"n": "count()"}}));
        for (k, v) in extra.as_object().unwrap() {
            q[k] = v.clone();
        }
        compile(&q).unwrap().id
    };
    assert_eq!(id(json!({"offset": 0})), id(json!({})));
    assert_ne!(id(json!({"offset": 5})), id(json!({})));
    assert!(compile(&detail_query(json!({"period": period, "limit": 10001}))).is_err());
    // A long skip over a detail is refused by what it would hold (one `let` here, so
    // three columns' worth with the day and the instrument); an aggregated table is not.
    let held = |extra: Value| compile(&detail_query(extra)).err().map(|e| e.code);
    assert_eq!(
        held(json!({"period": period, "limit": 10000, "offset": 1_000_000})),
        Some("QQL_LIMIT_EXCEEDED")
    );
    assert_eq!(
        held(json!({"period": period, "limit": 10000, "offset": 200_000})),
        None
    );
    assert!(
        compile(&query(json!({
            "period": period, "group_by": ["date"], "agg": {"n": "count()"}, "offset": 1_000_000,
        })))
        .is_ok()
    );
}

/// `sum(x)` and `sumsq(x)` are the sufficient statistics: with the count they give the mean and
/// the standard deviation back.
#[test]
fn the_sum_and_the_sum_of_squares_give_the_mean_and_the_deviation_back() {
    let mut w = world();
    let search = compile(&query(json!({
        "group_by": ["year(date)"],
        "agg": {
            "n": "known(prox)", "s": "sum(prox)", "q": "sumsq(prox)",
            "m": "mean(prox)", "sd": "std(prox)",
        },
    })))
    .unwrap();
    let out = run(&mut w.view, None, &search).unwrap();
    assert_eq!(out.columns, vec!["year(date)", "m", "n", "q", "s", "sd"]);
    assert!(!out.rows.is_empty());
    for row in &out.rows {
        let f = |c: usize| row[c].as_f64().unwrap();
        let (m, n, q, s, sd) = (f(1), f(2), f(3), f(4), f(5));
        assert!((s / n - m).abs() < 1e-9, "{row:?}");
        let variance = (q - s * s / n) / (n - 1.0);
        assert!((variance.sqrt() - sd).abs() < 1e-9, "{row:?}");
    }
}

/// `explain` of a search gives its size without running it (docs/spec/qql.md §2.9).
#[test]
fn a_search_explains_its_size_without_running() {
    let w = world();
    let search = compile(&query(json!({
        "group_by": ["segment(5)", "weekday(date)"],
        "agg": {"n": "count()", "m": "mean(r)"},
    })))
    .unwrap();
    let plan = qrp_qql::explain_search(&w.view, None, &search).unwrap();
    assert_eq!(plan["kind"], "search");
    assert_eq!(plan["from"], "2024-01-15");
    assert_eq!(plan["to"], "2024-04-30");
    let days = plan["decision_days"].as_u64().unwrap();
    assert!(days > 60, "{plan}");
    assert_eq!(plan["instruments"].as_u64().unwrap() as usize, CODES.len());
    assert!(plan["universe_rows"].as_u64().unwrap() <= days * CODES.len() as u64);
    assert_eq!(
        plan["tables"][0]["group_by"],
        json!(["segment(5)", "weekday(date)"])
    );
    assert!(plan["tables"][0]["groups_at_most"].as_u64().unwrap() >= days / 5);
    assert_eq!(plan["horizon"], 3);
    assert!(plan["refused"].is_null());
    // The same search runs: the plan did not change anything.
    let mut w = w;
    run(&mut w.view, None, &search).unwrap();
}

/// `bucket(x, k, full)`: a day with fewer than k known values puts those rows under key 0,
/// apart from the unknown ones (null); the other days are as `bucket(x, k)`.
#[test]
fn a_thin_day_has_its_own_bucket_key() {
    let mut w = world();
    let filter = json!({"where": "prox > 0.99"});
    let detail = run(
        &mut w.view,
        None,
        &compile(&per_row(filter.clone())).unwrap(),
    )
    .unwrap();
    let mut per_day: BTreeMap<String, usize> = BTreeMap::new();
    for row in &detail.rows {
        *per_day
            .entry(row[0].as_str().unwrap().to_owned())
            .or_default() += 1;
    }
    let counted = |w: &mut World, key: &str| {
        let mut q = json!({"group_by": [key], "agg": {"n": "count()"}});
        q["where"] = filter["where"].clone();
        let out = run(&mut w.view, None, &compile(&query(q)).unwrap()).unwrap();
        out.rows
            .iter()
            .map(|r| (r[0].clone(), r[1].as_u64().unwrap() as usize))
            .collect::<Vec<_>>()
    };
    let plain = counted(&mut w, "bucket(prox, 3)");
    let full = counted(&mut w, "bucket(prox, 3, full)");
    let thin_rows: usize = per_day.values().filter(|&&n| n < 3).sum();
    assert!(thin_rows > 0, "the data needs thin days: {per_day:?}");
    assert!(
        per_day.values().any(|&n| n >= 3),
        "and full days: {per_day:?}"
    );
    let zero = full.iter().find(|(k, _)| *k == json!(0)).map(|g| g.1);
    assert_eq!(zero, Some(thin_rows));
    // The rows of the full days keep their buckets; the others move to key 0.
    let total = |groups: &[(Value, usize)]| groups.iter().map(|g| g.1).sum::<usize>();
    assert_eq!(total(&plain), total(&full));
    assert!(plain.iter().all(|(k, _)| *k != json!(0)));
    let kept = |groups: &[(Value, usize)]| {
        groups
            .iter()
            .filter(|(k, _)| *k != json!(0))
            .map(|g| g.1)
            .sum::<usize>()
    };
    assert_eq!(kept(&full), total(&full) - thin_rows);
    // Every day thin: all the known rows are key 0; none is null (prox is known here).
    let all = counted(&mut w, "bucket(prox, 100, full)");
    assert_eq!(all, vec![(json!(0), total(&plain))]);
}

#[test]
fn a_thin_day_counts_only_the_rows_with_a_known_value() {
    let mut w = world();
    // `prox` where it is at least 0.995, unknown (a division by zero) on the other rows.
    let part = "if(prox >= 0.995, prox, prox / ((s.volume - 1000) / s.volume))";
    let detail = run(
        &mut w.view,
        None,
        &compile(&per_row(json!({"where": "prox > 0.99"}))).unwrap(),
    )
    .unwrap();
    let mut known: BTreeMap<String, usize> = BTreeMap::new();
    let mut unknown = 0;
    for row in &detail.rows {
        if row[2].as_f64().is_some_and(|p| p >= 0.995) {
            *known
                .entry(row[0].as_str().unwrap().to_owned())
                .or_default() += 1;
        } else {
            unknown += 1;
        }
    }
    let thin: usize = known.values().filter(|&&n| n < 3).sum();
    assert!(thin > 0 && known.values().any(|&n| n >= 3), "{known:?}");
    let out = run(
        &mut w.view,
        None,
        &compile(&query(json!({
            "where": "prox > 0.99",
            "group_by": [format!("bucket({part}, 3, full)")],
            "agg": {"n": "count()"},
        })))
        .unwrap(),
    )
    .unwrap();
    let n = |key: Value| {
        out.rows
            .iter()
            .find(|r| r[0] == key)
            .map(|r| r[1].as_u64().unwrap() as usize)
    };
    assert_eq!(n(json!(0)), Some(thin));
    assert_eq!(n(Value::Null), Some(unknown));
}

#[test]
fn bucket_full_is_only_for_group_by() {
    let error = compile(&query(json!({
        "sample_matched": {"by": ["bucket(prox, 3, full)"]},
        "group_by": ["year(date)"], "agg": {"n": "count()"},
    })))
    .err();
    assert!(error.is_some_and(|e| e.code == "QQL_INVALID_GROUP_BY"));
}

fn exit_definition() -> qrp_strategy::Definition {
    qrp_strategy::Definition {
        chart_reads: Vec::new(),
        exit_held: Some("position.bars_held >= $n | s.close < position.entry_price * 0.9".into()),
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: "$n:4\nimport primary jquants.equity.daily as s".into(),
        filter: None,
        entry: "s.close > 0".into(),
        exit: String::new(),
        exit1: Some("position.bars_held >= 2".into()),
        entry_threshold: qrp_strategy::Threshold::Value(0.5),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    }
}

fn compile_with_strategy(
    query: &Value,
    definition: &qrp_strategy::Definition,
) -> Result<qrp_qql::Search, qrp_qql::QqlError> {
    qrp_qql::compile_with(query, &qrp_dsl::expand::NoFeatures, &|strategy| {
        if strategy["id"] != "x" || strategy["version"] != 1 {
            return Err(qrp_qql::QqlError::new(
                "STRATEGY_NOT_FOUND",
                "no such version",
            ));
        }
        Ok(qrp_qql::portfolio::Resolved {
            source: json!({}),
            definition: definition.clone(),
        })
    })
}

/// `exits.<name>.strategy` reads the Strategy's declarations, Exit and exit1: the same
/// `exit_return` as the texts written by hand, and the id names the version, not the texts.
#[test]
fn an_exit_can_be_a_saved_strategys() {
    let mut w = world();
    let d = exit_definition();
    let by_reference = |extra: Value| {
        let mut exit = json!({"strategy": {"id": "x", "version": 1}, "horizon": 10});
        for (k, v) in extra.as_object().unwrap() {
            exit[k] = v.clone();
        }
        query(json!({
            "where": "prox >= 0.99",
            "exits": {"a": exit},
            "measure": {"x": "exit_return(a)"},
            "group_by": ["year(date)"],
            "agg": {"n": "count()", "m": "mean(x)", "d": "daily_mean(x)"},
        }))
    };
    let by_hand = query(json!({
        "where": "prox >= 0.99",
        "exits": {"a": {
            "declarations": d.declarations, "exit_held": d.exit_held, "exit1": d.exit1, "horizon": 10,
        }},
        "measure": {"x": "exit_return(a)"},
        "group_by": ["year(date)"],
        "agg": {"n": "count()", "m": "mean(x)", "d": "daily_mean(x)"},
    }));
    let referenced = compile_with_strategy(&by_reference(json!({})), &d).unwrap();
    assert_eq!(
        referenced.canonical["exits"]["a"],
        json!({"strategy": {"id": "x", "version": 1}, "horizon": 10, "lots": 2})
    );
    let one = run(&mut w.view, None, &referenced).unwrap();
    let other = run(&mut w.view, None, &compile(&by_hand).unwrap()).unwrap();
    let mean = one.columns.iter().position(|c| c == "m").unwrap();
    assert!(
        one.rows.iter().any(|r| r[mean].as_f64().is_some()),
        "{:?}",
        one.rows
    );
    assert_eq!((&one.columns, &one.rows), (&other.columns, &other.rows));
    // The costs and lots are the exit's own.
    let costed = compile_with_strategy(
        &by_reference(json!({"lots": 3, "commission_rate": 0.001})),
        &d,
    )
    .unwrap();
    assert_eq!(costed.canonical["exits"]["a"]["lots"], 3);
    assert_ne!(costed.id, referenced.id);

    // Refused: texts beside the Strategy, a Strategy that sells otherwise, a missing
    // version, and a call that cannot read Strategies.
    let code = |extra: Value, d: &qrp_strategy::Definition| {
        compile_with_strategy(&by_reference(extra), d)
            .err()
            .unwrap()
            .code
    };
    assert_eq!(
        code(json!({"exit": "s.close > 0"}), &d),
        "QQL_INVALID_QUERY"
    );
    assert_eq!(
        code(json!({"strategy": {"id": "x", "version": 2}}), &d),
        "STRATEGY_NOT_FOUND"
    );
    let mut signal = d.clone();
    signal.exit_signal = Some("s.close".into());
    signal.exit_threshold = Some(1.0);
    assert_eq!(code(json!({}), &signal), "QQL_INVALID_QUERY");
    let mut ratio = d.clone();
    ratio.exit1_ratio = Some(0.3);
    assert_eq!(code(json!({}), &ratio), "QQL_INVALID_QUERY");
    ratio.exit1_ratio = Some(0.5);
    assert!(compile_with_strategy(&by_reference(json!({})), &ratio).is_ok());
    // A Strategy with no exit1, or with one and no stages after it, is an exit as before.
    let mut plain = d.clone();
    plain.exit1 = None;
    assert!(compile_with_strategy(&by_reference(json!({})), &plain).is_ok());
    // Stages after the first (`exit2`..`exit4`, whatever their shares): `exit_return` sells only
    // the first, so the Preview's value is not what it would measure.
    for more in [vec![None], vec![Some(0.3)], vec![None, Some(0.5), None]] {
        let mut stages = d.clone();
        stages.exit_more_ratios = more;
        let error = compile_with_strategy(&by_reference(json!({})), &stages)
            .err()
            .unwrap();
        assert_eq!(error.code, "QQL_INVALID_QUERY");
        // The condition template takes its `exits` through the same check.
        let mut template = by_reference(json!({}));
        template["kind"] = json!("condition");
        template["condition"] = json!("prox >= 0.99");
        for key in [
            "where", "measure", "group_by", "agg", "limit", "order_by", "having",
        ] {
            template.as_object_mut().unwrap().remove(key);
        }
        let through_template = compile_with_strategy(&template, &stages).err().unwrap();
        assert_eq!(through_template.message, error.message);
        assert!(
            error.message.contains("exit2〜exit4") && error.message.contains("Preview"),
            "{}",
            error.message
        );
    }
    assert_eq!(
        compile(&by_reference(json!({}))).err().unwrap().code,
        "QQL_INVALID_QUERY"
    );
}

/// `fwd_open_return(h)` is the adjusted open `h + 1` sessions after the decision day over the
/// adjusted open of the next session, minus 1: the open-to-open return a population baseline
/// can be checked against.
#[test]
fn fwd_open_return_is_the_open_to_open_return_from_the_next_open() {
    let mut w = world();
    for h in [1usize, 3] {
        let search = compile(&per_row(json!({
            "measure": {"r": format!("fwd_open_return({h})")},
            "where": "prox >= 0.97",
        })))
        .unwrap();
        let out = run(&mut w.view, None, &search).unwrap();
        assert!(out.rows.len() > 50, "{}", out.rows.len());
        for row in &out.rows {
            let t = session_index(&w, row[0].as_str().unwrap());
            let k = CODES.iter().position(|c| id(c) == row[1]).unwrap();
            let rows = &w.rows[k];
            let cumulative = |s: usize| -> f64 {
                rows[..=s]
                    .iter()
                    .map(|r| r.map_or(1.0, |(_, _, f)| f))
                    .product()
            };
            let expected = match (
                rows.get(t + 1).copied().flatten(),
                rows.get(t + h + 1).copied().flatten(),
            ) {
                (Some((first, _, _)), Some((later, _, _))) => {
                    Some((later / cumulative(t + h + 1)) / (first / cumulative(t + 1)) - 1.0)
                }
                _ => None,
            };
            match expected {
                Some(r) => assert!(
                    (row[3].as_f64().unwrap() - r).abs() < 1e-12,
                    "h {h}: {row:?} {r}"
                ),
                None => assert!(row[3].is_null(), "h {h}: {row:?}"),
            }
        }
    }
}

/// USD/JPY at the day's two instants (`fx_session`) is a market value a search's expressions
/// read: a `let` of it is a column, a condition of it chooses the days and groups the rows.
#[test]
fn a_search_reads_usdjpy_at_nine_and_at_the_close_as_a_market_value() {
    let w = world();
    // 09:00 at 150, the close (15:00) at 149 + (t % 3): down, flat, up, in turn. Session 20
    // has no minute near the close.
    let level = |t: usize| 149.0 + (t % 3) as f64;
    let bars: Vec<qrp_data::FxBar> = w
        .sessions
        .iter()
        .enumerate()
        .flat_map(|(t, d)| {
            let at = |hour: i64, open: f64| qrp_data::FxBar {
                open_time: (i64::from(d.0) * 1440 + (hour - 9) * 60) * qrp_data::FX_MINUTE_MICROS,
                bid: [open; 4],
                ask: [open; 4],
            };
            let close = (t != 20).then(|| at(15, level(t)));
            std::iter::once(at(9, 150.0)).chain(close)
        })
        .collect();
    let plane = DataPlane::new(w._root.path());
    let mut ingest = plane.ingest().unwrap();
    ingest.add_fx_bars("USD_JPY", &bars).unwrap();
    ingest.publish().unwrap();
    let mut view = plane.open_view().unwrap();
    let with_fx = |extra: Value| {
        let mut q = query(extra);
        q["inputs"] = json!("input primary s: equity_bar\ninput fx: fx_session");
        q["let"]["move"] = json!("fx.close / fx.open - 1");
        q["let"]["yen_weaker"] = json!("fx.close > fx.open");
        q
    };
    let detail = run(
        &mut view,
        None,
        &compile(&with_fx(json!({
            "group_by": ["date", "code"],
            "agg": {"move": "mean(move)", "n": "count()"},
            "limit": 5000,
        })))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(detail.columns, vec!["date", "code", "move", "n"]);
    let first = session_index(&w, "2024-01-15");
    let mut weaker = 0.0;
    let mut days = std::collections::BTreeSet::new();
    for row in &detail.rows {
        let t = w
            .sessions
            .binary_search(&day(row[0].as_str().unwrap()))
            .unwrap();
        assert!(t >= first);
        days.insert(t);
        if t == 20 {
            assert!(row[2].is_null(), "{row:?}");
            continue;
        }
        let expected = level(t) / 150.0 - 1.0;
        assert!(
            (row[2].as_f64().unwrap() - expected).abs() < 1e-12,
            "{row:?}"
        );
        if t % 3 == 2 {
            weaker += row[3].as_f64().unwrap();
        }
    }
    assert!(days.contains(&20));
    // The condition chooses the rows of the days the yen was weaker at the close.
    let chosen = run(
        &mut view,
        None,
        &compile(&with_fx(json!({
            "where": "yen_weaker",
            "group_by": ["regime(yen_weaker)"],
            "agg": {"n": "count()"},
        })))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        chosen.rows.len(),
        1,
        "{:?} {:?}",
        chosen.columns,
        chosen.rows
    );
    assert_eq!(chosen.rows[0][1].as_f64(), Some(weaker));
    // The sector key is grouped by beside it (the key's own expression does not read it).
    let by_sector = run(
        &mut view,
        None,
        &compile(&{
            let mut q = with_fx(json!({
                "where": "yen_weaker",
                "group_by": ["sector(g)"],
                "agg": {"n": "count()"},
            }));
            q["inputs"] =
                json!("input primary s: equity_bar\ninput fx: fx_session\ninput g: sector33");
            q
        })
        .unwrap(),
    )
    .unwrap();
    let total: f64 = by_sector.rows.iter().map(|r| r[1].as_f64().unwrap()).sum();
    assert_eq!(total, weaker);
    assert_eq!(by_sector.rows.len(), 2, "{:?}", by_sector.rows);
    // Elsewhere than a search's expressions the input is refused: a saved Strategy's or a
    // Feature's source does not read it.
    let error = Program::compile(
        "input primary s: equity_bar\ninput fx: fx_session\nfx.close",
        Mode::Feature,
        &[],
    )
    .unwrap_err();
    assert_eq!(error[0].code, "DSL_FX_SESSION_ELSEWHERE");
}

/// A day without prices that carries an adjustment factor is not a row of the search (the
/// windows skip it, and the day has no price to show), but its factor is in the cumulative
/// factor of the days after it. Reading `close / adj_close` (the cumulative factor) of two
/// priced rows in a row and dividing the ratio by the later row's own factor leaves 1 when
/// nothing is hidden between them, and the hidden factor when a day without prices carried one.
#[test]
fn a_hidden_adjustment_of_a_day_without_prices_shows_in_the_cumulative_factor() {
    let (k, t) = NO_TRADE;
    let sector: fn(usize, usize) -> Option<&'static str> =
        |k, _| Some(if k % 2 == 0 { "0050" } else { "0100" });
    let flagged = |w: &mut World| {
        let q = json!({
            "let": {"c": "s.close / s.adj_close"},
            "where": "abs(c / lag(c, 1) / s.adjustment_factor - 1) > 0.000001",
            "group_by": ["code", "date"],
            "agg": {"n": "count()", "c": "mean(c)"},
        });
        run(&mut w.view, None, &compile(&query(q)).unwrap())
            .unwrap()
            .rows
    };
    let mut w = world_full(None, sector, &[(k, t, 0.5)]);
    let rows = flagged(&mut w);
    // The one priced row after the day without prices (session t + 1 of instrument 1); the
    // visible split of instrument 2 (its own factor on its own row) is not flagged.
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        rows[0][0],
        json!(format!("JP_{}", CODES[k].trim_end_matches('0')))
    );
    assert_eq!(rows[0][1], json!(w.sessions[t + 1].to_string()));
    assert_eq!(rows[0][2], json!(0.5));
    // Without a factor on that day nothing is flagged.
    assert!(flagged(&mut world()).is_empty());

    // Two days without prices in a row: one row, with the factors multiplied.
    let mut w = world_full(None, sector, &[(k, t, 0.5), (k, t + 1, 0.5)]);
    let rows = flagged(&mut w);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0][1], json!(w.sessions[t + 2].to_string()));
    assert_eq!(rows[0][2], json!(0.25));

    // Not seen: a day without prices before the first priced row of the instrument (no row
    // before it to compare with) or after its last one (no row after it to show it).
    let last = world().sessions.len() - 1;
    let mut w = world_full(None, sector, &[(k, 0, 0.5), (k, last, 0.5)]);
    assert!(flagged(&mut w).is_empty());
}
