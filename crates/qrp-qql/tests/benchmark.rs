//! The benchmarks over a small Data Plane built through `qrp-data` ingestion: their daily
//! returns are the ones computed here from the ingested rows and the search's universe,
//! the daily batch's appended file is bit for bit the one built over the whole period, a
//! search reads the same values with or without the file, and the Settings key the file.

use std::collections::BTreeMap;

use qrp_data::{DataPlane, Date, View};
use qrp_dsl::Settings;
use qrp_qql::benchmark::{self, Benchmark, Levels};
use qrp_qql::run;
use serde_json::{Value, json};
use tempfile::TempDir;

/// A search with no saved Features to call.
fn compile(query: &serde_json::Value) -> Result<qrp_qql::Search, qrp_qql::QqlError> {
    qrp_qql::compile(query, &qrp_dsl::expand::NoFeatures)
}

const CODES: [&str; 6] = ["13010", "13020", "13030", "13040", "13050", "13060"];

/// The sessions of the first publish; the second publishes the rest.
const FIRST: usize = 60;

const SETTINGS: Settings = Settings {
    target_gross_budget_jpy: 1_000_000,
    minimum_purchasable_lots: 1,
};

fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

fn close_of(k: usize, t: usize) -> f64 {
    let x = (t as f64 * (0.37 + k as f64 * 0.11)).sin() * 8.0 + (t * (k + 1)) as f64 * 0.05;
    let close = 100.0 * (k + 1) as f64 + x;
    if k == 5 { close * 1000.0 } else { close }
}

/// The open over the close of an instrument's session: not 1, so that the overnight and the
/// day's own move differ.
fn open_ratio(k: usize, t: usize) -> f64 {
    1.0 + 0.004 * ((t + 2 * k) % 5) as f64 - 0.008
}

struct World {
    root: TempDir,
    plane: DataPlane,
    sessions: Vec<Date>,
    /// Per instrument and session: the unadjusted close, the factor and the market cap,
    /// `None` without a row.
    rows: Vec<Vec<Option<(f64, f64, f64)>>>,
}

/// Weekdays 2024-01-01..=2024-04-30. Instrument 2 has no row on sessions 30..=32 and a
/// 1:2 split on session 50; instrument 3 has no market cap on session 20; instrument 4
/// is not classified before session 10; instrument 5 costs more than the budget. Only
/// the first [`FIRST`] sessions are published.
fn world() -> World {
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
    let mut rows = vec![vec![None; sessions.len()]; CODES.len()];
    for (k, rows) in rows.iter_mut().enumerate() {
        for (t, row) in rows.iter_mut().enumerate() {
            if k == 2 && (30..=32).contains(&t) {
                continue;
            }
            let factor = if k == 2 && t == 50 { 0.5 } else { 1.0 };
            let close = if k == 2 && t >= 50 {
                close_of(k, t) / 2.0
            } else {
                close_of(k, t)
            };
            let cap = if k == 3 && t == 20 {
                f64::NAN
            } else {
                close * 1000.0 * (k + 1) as f64
            };
            *row = Some((close, factor, cap));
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
    ingest.publish().unwrap();
    let world = World {
        root,
        plane,
        sessions,
        rows,
    };
    publish(&world, 0..FIRST);
    world
}

fn publish(world: &World, days: std::ops::Range<usize>) {
    let (mut bars, mut master, mut valuation) = (Vec::new(), Vec::new(), Vec::new());
    for (k, code) in CODES.iter().enumerate() {
        for t in days.clone() {
            let date = world.sessions[t].to_string();
            let Some((close, factor, cap)) = world.rows[k][t] else {
                continue;
            };
            bars.push(json!({
                "Date": date, "Code": code, "O": close * open_ratio(k, t), "H": close, "L": close, "C": close,
                "Vo": 1000.0, "AdjFactor": factor,
            }));
            if cap.is_finite() {
                valuation.push(json!({"Date": date, "Code": code, "MktCap": cap}));
            }
            if !(k == 4 && t < 10) {
                master.push(json!({
                    "Date": date, "Code": code, "CoName": "x",
                    "S33": if k % 2 == 0 { "0050" } else { "0100" }, "S33Nm": "x",
                    // Instruments 0..=2 are Prime, the others Standard.
                    "Mkt": if k < 3 { "0111" } else { "0112" }, "ProdCat": "011",
                }));
            }
        }
    }
    let body = |rows: Vec<Value>| json!({ "data": rows }).to_string().into_bytes();
    let mut ingest = world.plane.ingest().unwrap();
    ingest.add_daily_bars(&body(bars)).unwrap();
    ingest.add_master(&body(master)).unwrap();
    ingest.add_valuation(&body(valuation)).unwrap();
    ingest.publish().unwrap();
}

fn id(code: &str) -> String {
    qrp_data::instrument_id(code).unwrap()
}

fn bits(levels: &Levels) -> Vec<Vec<u64>> {
    levels
        .series
        .iter()
        .map(|s| s.iter().map(|v| v.to_bits()).collect())
        .collect()
}

/// The universe of each session, by the search's rows (`count()` per day and code).
fn universe(
    view: &mut View,
    last: usize,
    sessions: &[Date],
    inputs: Option<&str>,
) -> BTreeMap<(Date, String), ()> {
    let out = run(
        view,
        None,
        &compile(&with_inputs(
            json!({
                "kind": "search",
                "period": {"from": sessions[0].to_string(), "to": sessions[last].to_string()},
                "group_by": ["date", "code"],
                "agg": {"n": "count()"},
                "limit": 1000,
            }),
            inputs,
        ))
        .unwrap(),
    )
    .unwrap();
    assert!(!out.truncated);
    out.rows
        .iter()
        .map(|r| {
            (
                (
                    day(r[0].as_str().unwrap()),
                    r[1].as_str().unwrap().to_owned(),
                ),
                (),
            )
        })
        .collect()
}

/// `query` with the `inputs` declarations, when given.
fn with_inputs(mut query: Value, inputs: Option<&str>) -> Value {
    if let Some(inputs) = inputs {
        query["inputs"] = json!(inputs);
    }
    query
}

#[test]
fn daily_returns_are_the_members_returns_from_the_ingested_rows() {
    daily_returns(None, &[], 6);
}

/// A restriction to the Prime market is another universe: the benchmarks are the members'
/// of it (the Standard instruments are in neither the index nor the search's rows).
#[test]
fn restricted_benchmarks_are_the_returns_of_the_chosen_markets() {
    daily_returns(Some("input primary s: equity_bar markets 111"), &[111], 3);
    daily_returns(Some("input primary s: equity_bar markets 112"), &[112], 3);
}

fn daily_returns(inputs: Option<&str>, markets: &[u32], instruments: usize) {
    let w = world();
    publish(&w, FIRST..w.sessions.len());
    let mut view = w.plane.open_view().unwrap();
    let last = w.sessions.len() - 1;
    let members = universe(&mut view, last, &w.sessions, inputs);
    let codes: std::collections::BTreeSet<&String> = members.keys().map(|(_, c)| c).collect();
    assert!(codes.len() <= instruments, "{codes:?}");
    let adjusted = |k: usize, t: usize| -> Option<f64> {
        let (close, _, _) = w.rows[k][t]?;
        let cumulative: f64 = w.rows[k][..=t]
            .iter()
            .map(|r| r.map_or(1.0, |(_, f, _)| f))
            .product();
        Some(close / cumulative)
    };
    let adjusted_open = |k: usize, t: usize| -> Option<f64> {
        adjusted(k, t).map(|close| close * open_ratio(k, t))
    };
    // The members' returns from their previous observation, by session, and (in
    // `overnight`) their returns from that observation to the open.
    let mut expected = vec![[0.0; 4]; w.sessions.len()];
    let mut overnight = vec![[0.0; 4]; w.sessions.len()];
    for (t, (expected, overnight)) in expected.iter_mut().zip(&mut overnight).enumerate().skip(2) {
        let p = t - 1;
        let mut sums = [[0.0f64; 4]; 2];
        let mut nights = [[0.0f64; 4]; 2];
        for (k, code) in CODES.iter().enumerate() {
            if !members.contains_key(&(w.sessions[p], id(code))) {
                continue;
            }
            let Some(now) = adjusted(k, t) else { continue };
            let Some(before) = (0..t).rev().find_map(|s| adjusted(k, s)) else {
                continue;
            };
            let r = now / before - 1.0;
            let night = adjusted_open(k, t).map(|open| open / before - 1.0);
            let cap = w.rows[k][p].map_or(f64::NAN, |(_, _, c)| c);
            for (member, sum) in [true, k != 5].into_iter().zip(&mut sums) {
                if member {
                    sum[0] += r;
                    sum[1] += 1.0;
                    if cap.is_finite() {
                        sum[2] += cap * r;
                        sum[3] += cap;
                    }
                }
            }
            for (member, sum) in [true, k != 5].into_iter().zip(&mut nights) {
                if let (true, Some(night)) = (member, night) {
                    sum[0] += night;
                    sum[1] += 1.0;
                    if cap.is_finite() {
                        sum[2] += cap * night;
                        sum[3] += cap;
                    }
                }
            }
        }
        let ratio = |a: f64, b: f64| if b > 0.0 { a / b } else { 0.0 };
        *expected = [
            ratio(sums[0][0], sums[0][1]),
            ratio(sums[0][2], sums[0][3]),
            ratio(sums[1][0], sums[1][1]),
            ratio(sums[1][2], sums[1][3]),
        ];
        *overnight = [
            ratio(nights[0][0], nights[0][1]),
            ratio(nights[0][2], nights[0][3]),
            ratio(nights[1][0], nights[1][1]),
            ratio(nights[1][2], nights[1][3]),
        ];
    }
    // The gap of instrument 2 and its split are in the period. Without a price on the
    // last day of the gap it is not a member (rule 6), so the move over the gap (into
    // session 33) is in no benchmark; from session 34 it is again.
    // (Instrument 2 is Prime.)
    let prime = inputs.is_none() || markets == [111];
    assert_eq!(members.contains_key(&(w.sessions[29], id(CODES[2]))), prime);
    assert!(!members.contains_key(&(w.sessions[32], id(CODES[2]))));
    assert_eq!(members.contains_key(&(w.sessions[33], id(CODES[2]))), prime);
    // Read through the measures: the 1-session return decided on `t − 1` is day t's, from the
    // open of day t (the next session's open, as `fwd_return` starts) to its close: the
    // day's return with its overnight part taken out.
    let out = run(
        &mut view,
        Some(&SETTINGS),
        &compile(&with_inputs(
            json!({
                "kind": "search",
                "period": {"from": w.sessions[1].to_string(), "to": w.sessions[last].to_string()},
                "measure": {
                    "a": "mkt_return(1)", "b": "mkt_capw_return(1)",
                    "c": "budget_return(1)", "d": "budget_capw_return(1)",
                },
                "group_by": ["date"],
                "agg": {"a": "mean(a)", "b": "mean(b)", "c": "mean(c)", "d": "mean(d)"},
                "limit": 1000,
            }),
            inputs,
        ))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(out.columns, vec!["date", "a", "b", "c", "d"]);
    let mut checked = 0;
    for row in &out.rows {
        let t = w
            .sessions
            .binary_search(&day(row[0].as_str().unwrap()))
            .unwrap()
            + 1;
        if t > last {
            assert!(row[1].is_null(), "{row:?}");
            continue;
        }
        for (j, e) in expected[t].iter().enumerate() {
            let e = (1.0 + e) / (1.0 + overnight[t][j]) - 1.0;
            let got = row[1 + j].as_f64().unwrap();
            assert!(
                (got - e).abs() < 1e-12,
                "session {t} series {j}: {got} vs {e}"
            );
        }
        checked += 1;
    }
    assert_eq!(checked, last - 1);
    // Every benchmark moved, and the budget's differ from the universe's.
    let markets = qrp_dsl::MarketSet::from_codes(markets).unwrap();
    let restriction = qrp_dsl::Restriction {
        markets,
        ..qrp_dsl::Restriction::ALL
    };
    let levels = benchmark::levels(&mut view, Some(&SETTINGS), restriction).unwrap();
    assert_eq!(levels.dates, w.sessions);
    assert!(levels.series.iter().all(|s| s[0].is_nan() && s[1] == 1.0));
    // The budget's differ from the universe's by the instrument over the budget (5, Standard).
    if markets.codes() != [111] {
        assert_ne!(levels.series[0][last], levels.series[2][last]);
        assert_ne!(levels.series[1][last], levels.series[3][last]);
    }
    if !markets.is_all() {
        let all = benchmark::levels(&mut view, Some(&SETTINGS), qrp_dsl::Restriction::ALL).unwrap();
        assert_ne!(all.series[0][last], levels.series[0][last]);
    }
    let h = 20;
    let r = levels.ret(Benchmark::MarketCapw, 5, h);
    assert_eq!(
        r,
        levels.series[1][5 + h] / levels.series[1][5] - 1.0,
        "close to close"
    );
    // From the open of session 6: the overnight of session 6 is taken out of the level's move.
    let open = levels.ret_open(Benchmark::MarketCapw, 5, h);
    let night = levels.overnight[1][6];
    assert!(night != 0.0, "the fixture has an overnight move");
    assert!((open - ((1.0 + r) / (1.0 + night) - 1.0)).abs() < 1e-15);
    assert!(
        (night - overnight[6][1]).abs() < 1e-12,
        "{night} vs {}",
        overnight[6][1]
    );
    assert!(open != r);
    // No span (h = 0): nothing, not the overnight of a session outside it.
    assert!(levels.ret_open(Benchmark::MarketCapw, 5, 0).is_nan());
}

fn outcomes(report: &benchmark::Report) -> Vec<(&str, &str, usize)> {
    report
        .parts
        .iter()
        .map(|p| (p.name.as_str(), p.outcome, p.computed))
        .collect()
}

#[test]
fn the_appended_files_are_the_ones_built_over_the_whole_period() {
    let w = world();
    let mut view = w.plane.open_view().unwrap();
    let first = benchmark::update(&mut view, Some(&SETTINGS)).unwrap();
    assert_eq!(
        outcomes(&first),
        [
            ("market", "BUILT", FIRST),
            ("budget-10000-1", "BUILT", FIRST)
        ]
    );
    let again = benchmark::update(&mut view, Some(&SETTINGS)).unwrap();
    assert_eq!(
        outcomes(&again),
        [
            ("market", "UP_TO_DATE", 0),
            ("budget-10000-1", "UP_TO_DATE", 0)
        ]
    );
    publish(&w, FIRST..w.sessions.len());
    let mut view = w.plane.open_view().unwrap();
    // Before the batch, a search extends the files in memory with the same values.
    let in_memory =
        benchmark::levels(&mut view, Some(&SETTINGS), qrp_dsl::Restriction::ALL).unwrap();
    let rest = w.sessions.len() - FIRST;
    let appended = benchmark::update(&mut view, Some(&SETTINGS)).unwrap();
    assert_eq!(
        outcomes(&appended),
        [
            ("market", "APPENDED", rest),
            ("budget-10000-1", "APPENDED", rest)
        ]
    );
    assert_eq!(appended.through, w.sessions.last().copied());
    let dir = w.root.path().join("derived/benchmarks");
    let files = |dir: &std::path::Path| {
        ["market.bin", "budget-10000-1.bin"].map(|f| std::fs::read(dir.join(f)).unwrap())
    };
    let written = files(&dir);
    let read = benchmark::levels(&mut view, Some(&SETTINGS), qrp_dsl::Restriction::ALL).unwrap();
    assert_eq!(bits(&read), bits(&in_memory));
    // Over the whole period at once, without the files, and with a one-month window.
    view.set_derived_root(None);
    view.set_window_bytes(1);
    let whole = benchmark::levels(&mut view, Some(&SETTINGS), qrp_dsl::Restriction::ALL).unwrap();
    assert_eq!(whole.dates, read.dates);
    assert_eq!(bits(&whole), bits(&read));
    // A fresh store built in one go writes the same bytes.
    let copy = tempfile::tempdir().unwrap();
    let mut view = w.plane.open_view().unwrap();
    view.set_derived_root(Some(copy.path().to_owned()));
    benchmark::update(&mut view, Some(&SETTINGS)).unwrap();
    assert_eq!(files(&copy.path().join("benchmarks")), written);
}

#[test]
fn the_budget_files_are_per_price_cap_and_the_budget_needs_settings() {
    let w = world();
    let mut view = w.plane.open_view().unwrap();
    benchmark::update(&mut view, Some(&SETTINGS)).unwrap();
    let dir = w.root.path().join("derived/benchmarks");
    let market = std::fs::read(dir.join("market.bin")).unwrap();
    // The same price cap (10,000 yen) shares the budget's file; the universe's is kept.
    let same = Settings {
        target_gross_budget_jpy: 2_000_000,
        minimum_purchasable_lots: 2,
    };
    let shared = benchmark::update(&mut view, Some(&same)).unwrap();
    assert_eq!(
        outcomes(&shared),
        [
            ("market", "UP_TO_DATE", 0),
            ("budget-10000-1", "UP_TO_DATE", 0)
        ]
    );
    // Another cap builds its own file only; the unused one stays within the grace.
    let other = Settings {
        target_gross_budget_jpy: 50_000,
        minimum_purchasable_lots: 1,
    };
    let built = benchmark::update(&mut view, Some(&other)).unwrap();
    assert_eq!(
        outcomes(&built),
        [
            ("market", "UP_TO_DATE", 0),
            ("budget-500-1", "BUILT", FIRST)
        ]
    );
    assert!(built.removed.is_empty());
    assert!(dir.join("budget-10000-1.bin").exists());
    assert_eq!(std::fs::read(dir.join("market.bin")).unwrap(), market);
    let levels_other =
        benchmark::levels(&mut view, Some(&other), qrp_dsl::Restriction::ALL).unwrap();
    let levels_first =
        benchmark::levels(&mut view, Some(&SETTINGS), qrp_dsl::Restriction::ALL).unwrap();
    assert_eq!(bits(&levels_other)[..2], bits(&levels_first)[..2]);
    assert_ne!(bits(&levels_other)[2], bits(&levels_first)[2]);
    // Unused past the grace: removed by the next update.
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 86_400);
    std::fs::File::options()
        .write(true)
        .open(dir.join("budget-10000-1.bin"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    let pruned = benchmark::update(&mut view, Some(&other)).unwrap();
    assert_eq!(pruned.removed, ["budget-10000-1.bin"]);
    let without = benchmark::update(&mut view, None).unwrap();
    assert_eq!(outcomes(&without), [("market", "UP_TO_DATE", 0)]);
    let levels = benchmark::levels(&mut view, None, qrp_dsl::Restriction::ALL).unwrap();
    assert!(levels.series[2].iter().all(|v| v.is_nan()));
    assert!(levels.series[0][FIRST - 1].is_finite());
    let query = |measure: &str| {
        json!({
            "kind": "search",
            "period": {"from": "2024-02-01", "to": "2024-02-29"},
            "measure": {"m": measure},
            "agg": {"m": "mean(m)"},
        })
    };
    let refused = run(
        &mut view,
        None,
        &compile(&query("budget_return(5)")).unwrap(),
    );
    assert_eq!(refused.unwrap_err().code, "SETTINGS_REQUIRED");
    assert!(run(&mut view, None, &compile(&query("mkt_return(5)")).unwrap()).is_ok());
    // The benchmarks are measures: look-ahead elsewhere is refused.
    let mut lookahead = query("mkt_return(5)");
    lookahead["where"] = json!("mkt_return(5) > 0");
    assert_eq!(compile(&lookahead).err().unwrap().code, "QQL_LOOKAHEAD");
}
