//! The same question as `fx_exact_reference.rs`, for the daily bars of the stocks (旧番号 1384): of
//! the days where two moving means of the close are exactly the same number (an exact tie,
//! worked out from the whole yen with integers), how many does the `f64` comparison of the
//! evaluator that the Preview, `instruments`, `portfolio` and `exit_return` all read call
//! `>` or `<`? Counted through `search` (the `where` of two `rolling_mean`s). Synthetic bars
//! only; the closes are whole yen or tenths of a yen (as their text gives them), with runs of
//! one price and small steps.

use qrp_data::{DataPlane, Date, View};
use qrp_qql::instruments::{compile as compile_instruments, run_with};
use qrp_qql::portfolio::Resolved;
use qrp_strategy::script::{lift, lower};
use qrp_strategy::{Definition, Threshold};
use serde_json::{Value, json};

const CODES: [&str; 6] = ["13010", "13020", "13030", "13040", "13050", "13060"];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^ (x >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

/// The closes of every code, a whole yen each (`plateau`: runs of one price).
fn closes(seed: u64, sessions: usize, plateau: bool) -> Vec<Vec<i64>> {
    let mut rng = Rng(seed);
    CODES
        .iter()
        .enumerate()
        .map(|(k, _)| {
            let mut level = 1000 * (k as i64 + 1);
            let mut hold = 0;
            (0..sessions)
                .map(|_| {
                    if hold > 0 {
                        hold -= 1;
                    } else {
                        if plateau && rng.below(3) == 0 {
                            hold = rng.below(25);
                        }
                        level += rng.below(7) as i64 - 3;
                    }
                    level
                })
                .collect()
        })
        .collect()
}

fn world(closes: &[Vec<i64>], tick: f64) -> (TempDir, View, Vec<Date>) {
    let mut calendar = Vec::new();
    let mut d = day("2024-01-01");
    while calendar.iter().filter(|(_, s)| *s == 1).count() < closes[0].len() {
        calendar.push((d, u8::from((d.0 + 3).rem_euclid(7) < 5)));
        d = d.next();
    }
    let sessions: Vec<Date> = calendar
        .iter()
        .filter(|(_, s)| *s == 1)
        .map(|(d, _)| *d)
        .collect();
    let (mut bars, mut master) = (Vec::new(), Vec::new());
    for (k, code) in CODES.iter().enumerate() {
        for (t, date) in sessions.iter().enumerate() {
            // A price as its decimal text gives it (the f64 nearest to the decimal), not the
            // product of a count and a tick (3 * 0.1 is 0.30000000000000004).
            let c = if tick == 1.0 {
                closes[k][t] as f64
            } else {
                closes[k][t] as f64 / 10.0
            };
            bars.push(json!({
                "Date": date.to_string(), "Code": code,
                "O": c, "H": c + 1.0, "L": c - 1.0, "C": c, "Vo": 1000.0, "AdjFactor": 1.0,
            }));
            master.push(json!({
                "Date": date.to_string(), "Code": code, "CoName": "x",
                "S33": "0050", "S33Nm": "x", "Mkt": "0111", "ProdCat": "011",
            }));
        }
    }
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let rows: Vec<Value> = calendar
        .iter()
        .map(|(d, s)| json!({"Date": d.to_string(), "HolDiv": s.to_string()}))
        .collect();
    ingest
        .add_calendar(
            json!({ "data": rows }).to_string().as_bytes(),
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
    (root, view, sessions)
}

use tempfile::TempDir;

fn count(view: &mut View, from: Date, to: Date, condition: &str) -> u64 {
    let query = json!({
        "kind": "search",
        "period": {"from": from.to_string(), "to": to.to_string()},
        "where": condition,
        "agg": {"n": "count()"},
    });
    let search = qrp_qql::compile(&query, &qrp_dsl::expand::NoFeatures).unwrap();
    let out = qrp_qql::run(view, None, &search).unwrap();
    out.rows
        .first()
        .and_then(|row| row.last())
        .and_then(|cell| cell.as_u64().or_else(|| cell.as_f64().map(|v| v as u64)))
        .unwrap_or(0)
}

fn run_case(label: &str, plateau: bool, tick: f64, fast: usize, slow: usize, seeds: u64) {
    let (mut days, mut ties, mut exact_gt, mut exact_lt) = (0u64, 0u64, 0u64, 0u64);
    let (mut cpu_gt, mut cpu_lt) = (0u64, 0u64);
    for seed in 1..=seeds {
        let data = closes(seed * 104_729, 400, plateau);
        let (_root, mut view, sessions) = world(&data, tick);
        let start = slow; // the first session of the period: the means are whole from here on
        let (from, to) = (sessions[start], sessions[sessions.len() - 1]);
        let condition =
            |op: &str| format!("rolling_mean(s.close, {fast}) {op} rolling_mean(s.close, {slow})");
        cpu_gt += count(&mut view, from, to, &condition(">"));
        cpu_lt += count(&mut view, from, to, &condition("<"));
        for series in &data {
            for t in start..series.len() {
                let sum = |len: usize| series[t + 1 - len..=t].iter().sum::<i64>() as i128;
                let diff = sum(fast) * slow as i128 - sum(slow) * fast as i128;
                days += 1;
                match diff.signum() {
                    1 => exact_gt += 1,
                    -1 => exact_lt += 1,
                    _ => ties += 1,
                }
            }
        }
    }
    // The `f64` says `>` on a tie when it counts more than the exact `>`: nothing else
    // can make the counts differ (the means differ by more than their rounding elsewhere).
    println!(
        "STOCKTIES|{label}|fast={fast}|slow={slow}|days={days}|exact_ties={ties}|exact_gt={exact_gt}|f64_gt={cpu_gt}|exact_lt={exact_lt}|f64_lt={cpu_lt}|f64_gt_on_ties={}|f64_lt_on_ties={}",
        cpu_gt as i64 - exact_gt as i64,
        cpu_lt as i64 - exact_lt as i64,
    );
    assert!(
        cpu_gt >= exact_gt && cpu_lt >= exact_lt,
        "{label}: the f64 comparison lost a day the exact one has"
    );
    assert!(
        (cpu_gt - exact_gt) + (cpu_lt - exact_lt) <= ties,
        "{label}: the f64 comparison differs on more days than the ties"
    );
    // No day is decided by rounding (whole yen: the sums were exact already; tenths of a yen
    // read from their text: the means are the nearest `f64` to the decimal mean, 旧番号 1384; before
    // it 28 + 44 of the 851 ties of 5/20 and 29 + 40 of the 3,061 of 3/12 were).
    assert_eq!((cpu_gt, cpu_lt), (exact_gt, exact_lt), "{label}");
}

#[test]
fn on_the_days_two_means_are_the_same_number_the_f64_comparison_is_decided_by_rounding() {
    // Whole yen: the window sums are exact in f64 and the division is correctly rounded, so
    // equal means are equal numbers (no day is decided by rounding).
    run_case("walk_1yen", false, 1.0, 5, 20, 4);
    run_case("plateau_1yen", true, 1.0, 5, 20, 4);
    run_case("plateau_1yen", true, 1.0, 3, 12, 4);
    // Tenths of a yen (J-Quants prices have decimals on the low-priced stocks): the closes are
    // not exact in f64 (the nearest to their decimals), and the means are the nearest `f64` to
    // the decimal mean, so equal means are equal numbers.
    run_case("plateau_0.1yen", true, 0.1, 5, 20, 4);
    run_case("plateau_0.1yen", true, 0.1, 3, 12, 4);
}

/// An Entry and an Exit that are the two sides of the comparison of two means: the trades of
/// `instruments` on the direct path (no settings) and on the engine's path (settings) are the
/// same, also on the days the two means are the same number.
fn cross_definition(fast: usize, slow: usize) -> Definition {
    Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: "import primary jquants.equity.daily as s".into(),
        filter: None,
        entry: format!(
            "linear_score(rolling_mean(s.close, {fast}) - rolling_mean(s.close, {slow}), -1, 1)"
        ),
        exit: format!("rolling_mean(s.close, {fast}) < rolling_mean(s.close, {slow})"),
        exit1: None,
        entry_threshold: Threshold::Value(0.5),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    }
}

fn resolve(_: &Value) -> Result<Resolved, qrp_qql::QqlError> {
    unreachable!("the strategy is written out in the query")
}

fn instruments(
    view: &mut View,
    definition: &Definition,
    from: Date,
    to: Date,
    engine: bool,
) -> Value {
    let mut q = json!({
        "kind": "instruments",
        "strategy": {"definition": {"script": lift(definition)}},
        "parameters": {},
        "period": {"from": from.to_string(), "to": to.to_string()},
        "commission_rate": 0.001,
        "slippage_bps": 5.0,
        "top": 100,
    });
    if engine {
        q["settings"] = json!({
            "target_gross_budget_jpy": 1_000_000_000_000_000u64,
            "minimum_purchasable_lots": 1,
        });
    }
    let resolver = |strategy: &Value| -> Result<Resolved, qrp_qql::QqlError> {
        let script = strategy["definition"]["script"].as_str().unwrap();
        Ok(Resolved {
            source: strategy["definition"].clone(),
            definition: lower(script).unwrap().definition(),
        })
    };
    let _ = resolve;
    let parsed = compile_instruments(&q, &resolver).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    run_with(view, &parsed, &scratch.path().join("run"), &|stage| {
        compile_instruments(stage, &resolver)
    })
    .unwrap()
}

#[test]
fn the_direct_path_and_the_engine_trade_alike_on_the_days_two_means_are_the_same() {
    for (tick, label) in [(1.0, "1yen"), (0.1, "0.1yen")] {
        let (mut compared, mut differ, mut trades_all) = (0, 0, 0u64);
        for seed in 1..=4u64 {
            let data = closes(seed * 7919, 400, true);
            let (_root, mut view, sessions) = world(&data, tick);
            let (from, to) = (sessions[20], sessions[sessions.len() - 1]);
            for (fast, slow) in [(5, 20), (3, 12)] {
                let definition = cross_definition(fast, slow);
                let a = instruments(&mut view, &definition, from, to, false);
                let b = instruments(&mut view, &definition, from, to, true);
                compared += 1;
                trades_all += a["trades"]["total"].as_u64().unwrap_or(0);
                let mut why = Vec::new();
                for key in ["instruments", "trades", "d"] {
                    if a[key] != b[key] {
                        why.push(key);
                    }
                }
                if !why.is_empty() {
                    differ += 1;
                    println!("STOCKPATH|{label}|seed={seed}|{fast}:{slow}|differ={why:?}");
                }
            }
        }
        println!(
            "STOCKPATH|{label}|compared={compared}|differ={differ}|trades_direct_total={trades_all}"
        );
        assert_eq!(differ, 0, "{label}");
    }
}
