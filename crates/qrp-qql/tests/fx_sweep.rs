//! A sweep (`qrp_qql::fx_sweep`) over a small Data Plane of synthetic 1-minute bars: its rows
//! are those of the synchronous `fx_trial_vary` (every column of every run, and the order of a
//! page), a stopped sweep keeps the runs that finished and goes on from the next one, and one
//! of more runs than the synchronous query takes is worked through.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use qrp_data::{DataPlane, Date, FX_MINUTE_MICROS, FxBar, View};
use qrp_qql::fx_sweep::{Outcome, SweepPlan, Table, Work};
use qrp_qql::fx_trial::briefs;
use qrp_qql::fx_trial_vary::{self, Rows};
use serde_json::{Value, json};
use tempfile::TempDir;

/// USD/JPY, every minute of two days from 2024-02-28 21:00 UTC; the level swings.
fn world() -> (TempDir, View) {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let first =
        (i64::from(Date::parse("2024-02-28").unwrap().0) * 1440 + 21 * 60) * FX_MINUTE_MICROS;
    let level = |m: i64| 150.0 + ((m as f64 / 97.0).sin() * 500.0).round() / 1000.0;
    let bars: Vec<FxBar> = (0..2 * 1440)
        .map(|m: i64| {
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

/// Two names: the window of a mean (`n`) and the bars a trade is held (`held`).
fn query(windows: std::ops::Range<i64>, holds: std::ops::Range<i64>) -> Value {
    json!({
        "kind": "fx_trial_vary", "asset": "gmo.fx.usdjpy.m1", "frame": "m15",
        "from": "2024-02-29T06:00", "to": "2024-03-02T06:00",
        "let": {"ma": "rolling_mean(m.close, n)"},
        "long": {"entry": "m.close > ma", "max_bars": "held"},
        "slippage_bps": 0,
        "vary": [
            {"name": "n", "values": windows.collect::<Vec<_>>()},
            {"name": "held", "values": holds.collect::<Vec<_>>()},
        ],
    })
}

/// The rows of the synchronous query, as its answer says them.
fn synchronous(view: &View, asked: &Value) -> Value {
    let vary = fx_trial_vary::compile(asked).unwrap();
    let made = vary.runs().unwrap();
    let trials: Vec<_> = made.iter().map(|(_, trial)| trial).collect();
    let mut rows = Rows::default();
    let mut at = 0;
    qrp_dsl::with_running_sums(true, || {
        briefs(
            view,
            &trials,
            vary.max_runs,
            false,
            None,
            None,
            &mut |one| {
                rows.add(&vary, &made[at].0, &one);
                at += 1;
            },
        )
    })
    .unwrap();
    rows.answer(&vary).unwrap()
}

fn run(
    plan: &SweepPlan,
    table: &Mutex<Table>,
    view: &View,
    stamp: &str,
    stop: &AtomicBool,
    block: usize,
    after_block: &mut dyn FnMut(usize),
) -> Result<Outcome, qrp_qql::QqlError> {
    let work = Work {
        view,
        stamp,
        times: None,
        stop,
        block,
    };
    qrp_qql::fx_sweep::run(plan, table, &work, after_block)
}

fn rows_of(table: &Table) -> Vec<Value> {
    (0..table.len())
        .map(|run| Value::Array(table.row(run).unwrap()))
        .collect()
}

fn sweep_whole(view: &View, plan: &SweepPlan, block: usize) -> Table {
    let table = Mutex::new(Table::new(plan, "stamp"));
    let outcome = run(
        plan,
        &table,
        view,
        "stamp",
        &AtomicBool::new(false),
        block,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(outcome, Outcome::Complete);
    table.into_inner().unwrap()
}

#[test]
fn a_sweep_gives_the_rows_of_the_synchronous_query() {
    let (_root, view) = world();
    // 25 windows × 40 holds = 1,000 runs.
    let asked = query(2..27, 1..41);
    let answer = synchronous(&view, &asked);
    let expected = answer["runs"]["rows"].as_array().unwrap();
    assert_eq!(expected.len(), 1000);
    let plan = SweepPlan::new(&asked).unwrap();
    assert_eq!(plan.total(), 1000);
    assert_eq!(
        plan.columns(),
        answer["runs"]["columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c.as_str().unwrap())
            .collect::<Vec<_>>()
    );
    // Blocks of any size give the same rows (the last one shorter).
    for block in [1000, 128, 37] {
        let table = sweep_whole(&view, &plan, block);
        assert_eq!(table.len(), 1000);
        assert_eq!(rows_of(&table), *expected, "block {block}");
        assert_eq!(table.alike()["pair"], answer["pair"]);
        assert_eq!(table.alike()["frame"], answer["frame"]);
    }
    // Some of them traded: the rows are not all empty.
    assert!(
        expected.iter().any(|row| row[2].as_u64().unwrap_or(0) > 0),
        "no run traded"
    );
}

#[test]
fn a_page_is_the_rows_in_order_and_ordered_by_a_column() {
    let (_root, view) = world();
    let asked = query(2..27, 1..41);
    let answer = synchronous(&view, &asked);
    let expected = answer["runs"]["rows"].as_array().unwrap().clone();
    let plan = SweepPlan::new(&asked).unwrap();
    let table = sweep_whole(&view, &plan, 250);
    let (page, total) = table.page(10, 5, None).unwrap();
    assert_eq!(total, 1000);
    assert_eq!(
        page.iter().cloned().map(Value::Array).collect::<Vec<_>>(),
        expected[10..15]
    );
    // Ordered by `mean_return`, the largest first; a run without one (null) last; the same
    // figure, the earlier run first. The reference is worked out here, apart.
    let columns = plan.columns();
    let by = columns.iter().position(|c| *c == "mean_return").unwrap();
    for descending in [true, false] {
        let mut order: Vec<usize> = (0..expected.len()).collect();
        order.sort_by(|a, b| {
            let (x, y) = (expected[*a][by].as_f64(), expected[*b][by].as_f64());
            match (x, y) {
                (Some(x), Some(y)) => {
                    let o = x.partial_cmp(&y).unwrap();
                    (if descending { o.reverse() } else { o }).then(a.cmp(b))
                }
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.cmp(b),
            }
        });
        for (offset, limit) in [(0, 20), (500, 20), (990, 50)] {
            let (page, _) = table.page(offset, limit, Some((by, descending))).unwrap();
            let want: Vec<Value> = order
                .iter()
                .skip(offset)
                .take(limit)
                .map(|run| expected[*run].clone())
                .collect();
            assert_eq!(
                page.into_iter().map(Value::Array).collect::<Vec<_>>(),
                want,
                "descending {descending} at {offset}"
            );
        }
    }
    assert!(table.page(0, 5, Some((99, true))).is_err());
}

#[test]
fn a_stopped_sweep_keeps_what_finished_and_goes_on_from_the_next_run() {
    let (_root, view) = world();
    let asked = query(2..27, 1..41);
    let expected = synchronous(&view, &asked)["runs"]["rows"]
        .as_array()
        .unwrap()
        .clone();
    let plan = SweepPlan::new(&asked).unwrap();
    let table = Mutex::new(Table::new(&plan, "stamp"));
    let stop = AtomicBool::new(false);
    let mut told = Vec::new();
    let outcome = run(&plan, &table, &view, "stamp", &stop, 100, &mut |done| {
        told.push(done);
        if done >= 300 {
            stop.store(true, Ordering::Relaxed);
        }
    })
    .unwrap();
    assert_eq!(outcome, Outcome::Cancelled);
    assert_eq!(told, vec![100, 200, 300]);
    {
        let table = table.lock().unwrap();
        assert_eq!(table.len(), 300);
        assert_eq!(rows_of(&table), expected[..300]);
        // What is done can be paged while the rest is not.
        assert_eq!(table.page(290, 50, None).unwrap().0.len(), 10);
    }
    // Another block size going on: no run twice, none left out.
    stop.store(false, Ordering::Relaxed);
    let outcome = run(&plan, &table, &view, "stamp", &stop, 77, &mut |_| {}).unwrap();
    assert_eq!(outcome, Outcome::Complete);
    assert_eq!(rows_of(&table.lock().unwrap()), expected);
    // Told again, a finished sweep has nothing to do.
    let outcome = run(&plan, &table, &view, "stamp", &stop, 77, &mut |_| {}).unwrap();
    assert_eq!(outcome, Outcome::Complete);
}

/// Stopped from another thread while a block runs (at three moments, so that it falls before
/// the trials, among them, or after): whatever finished is the first runs, and going on makes
/// the same rows.
#[test]
fn a_sweep_stopped_while_a_block_runs_keeps_its_first_runs() {
    let (_root, view) = world();
    let asked = query(2..27, 1..41);
    let expected = synchronous(&view, &asked)["runs"]["rows"]
        .as_array()
        .unwrap()
        .clone();
    let plan = SweepPlan::new(&asked).unwrap();
    for after in [30, 150, 300] {
        let table = Mutex::new(Table::new(&plan, "stamp"));
        let stop = AtomicBool::new(false);
        let outcome = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(after));
                stop.store(true, Ordering::Relaxed);
            });
            run(&plan, &table, &view, "stamp", &stop, 1000, &mut |_| {}).unwrap()
        });
        let kept = table.lock().unwrap().len();
        assert_eq!(
            outcome == Outcome::Complete,
            kept == 1000,
            "after {after} ms"
        );
        assert_eq!(rows_of(&table.lock().unwrap()), expected[..kept]);
        stop.store(false, Ordering::Relaxed);
        run(&plan, &table, &view, "stamp", &stop, 1000, &mut |_| {}).unwrap();
        assert_eq!(rows_of(&table.lock().unwrap()), expected);
    }
}

#[test]
fn a_sweep_goes_on_only_over_the_same_sweep_and_the_same_data() {
    let (_root, view) = world();
    let plan = SweepPlan::new(&query(2..7, 1..6)).unwrap();
    let other = SweepPlan::new(&query(2..7, 1..7)).unwrap();
    assert_ne!(plan.fingerprint(), other.fingerprint());
    assert_eq!(
        plan.fingerprint(),
        SweepPlan::new(&query(2..7, 1..6)).unwrap().fingerprint()
    );
    let table = Mutex::new(Table::new(&plan, "stamp-1"));
    let stop = AtomicBool::new(false);
    let refused = run(&other, &table, &view, "stamp-1", &stop, 10, &mut |_| {})
        .err()
        .unwrap();
    assert_eq!(refused.code, "QQL_SWEEP_MISMATCH");
    // A table with nothing in it is of the data it is first run over; after a block it is of
    // that data only.
    let outcome = run(&plan, &table, &view, "stamp-1", &stop, 10, &mut |_| {
        stop.store(true, Ordering::Relaxed)
    })
    .unwrap();
    assert_eq!(outcome, Outcome::Cancelled);
    assert_eq!(table.lock().unwrap().len(), 10);
    assert_eq!(table.lock().unwrap().stamp(), "stamp-1");
    stop.store(false, Ordering::Relaxed);
    let refused = run(&plan, &table, &view, "stamp-2", &stop, 10, &mut |_| {})
        .err()
        .unwrap();
    assert_eq!(refused.code, "QQL_SWEEP_MISMATCH");
    assert_eq!(table.lock().unwrap().len(), 10);
}

/// The stamp of a sweep is what its runs read (旧Issue 2088): another pair's bars published in
/// between leave it as it was, a changed bar of the pair it reads does not, and a query that
/// reads more than bars and the calendar has none.
#[test]
fn what_the_runs_read_is_the_stamp_not_the_number_of_the_view() {
    let (root, view) = world();
    let plan = SweepPlan::new(&query(2..7, 1..6)).unwrap();
    let before = plan.reads_digest(&view).unwrap();
    assert_eq!(before.len(), 64);
    // The same view, the same digest.
    assert_eq!(plan.reads_digest(&view).unwrap(), before);

    let plane = DataPlane::new(root.path());
    let bar = |open_time: i64, level: f64| FxBar {
        open_time,
        bid: [level, level + 0.01, level - 0.01, level],
        ask: [level + 0.004, level + 0.014, level - 0.006, level + 0.004],
    };
    let first =
        (i64::from(Date::parse("2024-02-28").unwrap().0) * 1440 + 21 * 60) * FX_MINUTE_MICROS;

    // Bars of another pair, which the query does not read: another view, the same digest.
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_fx_bars(
            "EUR_USD",
            &[bar(first, 1.08), bar(first + FX_MINUTE_MICROS, 1.081)],
        )
        .unwrap();
    ingest.publish().unwrap();
    let other_pair = plane.open_view().unwrap();
    assert_ne!(other_pair.number(), view.number());
    assert_eq!(plan.reads_digest(&other_pair).unwrap(), before);

    // A bar more of the pair it reads: another digest.
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_fx_bars(
            "USD_JPY",
            &[bar(first + 2 * 1440 * FX_MINUTE_MICROS, 150.0)],
        )
        .unwrap();
    ingest.publish().unwrap();
    let more = plane.open_view().unwrap();
    let changed = plan.reads_digest(&more).unwrap();
    assert_ne!(changed, before);

    // A pair named in an expression is read too: its bars are in the digest.
    let reads_eur = |view: &View| {
        let mut asked = query(2..7, 1..6);
        asked["long"]["entry"] = json!("m.close > ma & eurusd.close > 0");
        SweepPlan::new(&asked).unwrap().reads_digest(view).unwrap()
    };
    assert_ne!(reads_eur(&view), reads_eur(&other_pair));

    // A policy rate is read from the Data Plane beside the bars: no digest, the caller keeps
    // the view's number.
    let mut asked = query(2..7, 1..6);
    asked["long"]["entry"] = json!("m.close > ma & m.base_rate > -1000");
    assert_eq!(SweepPlan::new(&asked).unwrap().reads_digest(&view), None);
}

#[test]
fn a_sweep_refuses_what_it_does_not_take() {
    for (key, value) in [
        ("sample", json!({"runs": 10})),
        ("narrow", json!({"runs": 10})),
        ("roll", json!({})),
        ("chance", json!({})),
        ("days", json!(true)),
        ("assets", json!(["a", "b"])),
        ("stream", json!(true)),
    ] {
        let mut asked = query(2..7, 1..6);
        asked[key] = value;
        let refused = SweepPlan::new(&asked).err().unwrap();
        assert_eq!(refused.code, "QQL_INVALID_QUERY", "{key}");
        assert!(refused.message.contains(key), "{}", refused.message);
    }
    // Values that repeat, one value alone, a name nothing reads.
    let mut asked = query(2..7, 1..6);
    asked["vary"][0]["values"] = json!([3, 3.0, 4]);
    assert!(SweepPlan::new(&asked).is_err());
    asked["vary"][0]["values"] = json!([3]);
    assert!(SweepPlan::new(&asked).is_err());
    let mut asked = query(2..7, 1..6);
    asked["vary"][1]["name"] = json!("unread");
    assert!(SweepPlan::new(&asked).is_err());
    // Too many for a first-stage sweep (1,000 × 1,001 runs).
    let refused = SweepPlan::new(&query(2..1002, 1..1002)).err().unwrap();
    assert_eq!(refused.code, "QQL_TOO_LARGE");
}

/// More runs than the synchronous query takes (10,000): this sweep has 10,201. The rows of
/// runs spread over it agree with the same runs made one by one as an `fx_trial`, in what is
/// whole (trades, wins, losses).
#[test]
fn a_sweep_of_more_runs_than_the_synchronous_query_takes_is_worked_through() {
    let (_root, view) = world();
    let asked = query(2..103, 1..102);
    let refused = fx_trial_vary::compile(&asked).err().unwrap();
    assert_eq!(refused.code, "QQL_TOO_LARGE");
    let plan = SweepPlan::new(&asked).unwrap();
    assert_eq!(plan.total(), 101 * 101);
    let table = sweep_whole(&view, &plan, 1000);
    assert_eq!(table.len(), 101 * 101);
    let columns = plan.columns();
    let at = |name: &str| columns.iter().position(|c| *c == name).unwrap();
    for run in [0usize, 1, 100, 101, 5000, 7777, 10200] {
        let point = plan.point(run);
        let mut one = asked.clone();
        one["kind"] = json!("fx_trial");
        one.as_object_mut().unwrap().remove("vary");
        one["let"]["ma"] = json!(format!("rolling_mean(m.close, {})", point[0]));
        one["long"]["max_bars"] = point[1].clone();
        let result =
            qrp_qql::fx_trial::run(&view, &qrp_qql::fx_trial::compile(&one).unwrap()).unwrap();
        let row = table.row(run).unwrap();
        assert_eq!(row[0], point[0]);
        assert_eq!(row[1], point[1]);
        for key in ["trades", "wins", "losses"] {
            assert_eq!(
                row[at(key)],
                result["summary"]["all"][key],
                "{key} of run {run}"
            );
        }
    }
}

/// A measurement, not a check: how long a sweep of `QRP_SWEEP_WINDOWS` × `QRP_SWEEP_HOLDS`
/// runs takes over the two days of the world, what its rows take, and the process's peak
/// memory. `cargo test --release -p qrp-qql --test fx_sweep -- --ignored --nocapture measured`
#[test]
#[ignore = "a measurement, not a check"]
fn measured() {
    let number = |key: &str, or: i64| std::env::var(key).map_or(or, |n| n.parse().unwrap());
    let (windows, holds) = (
        number("QRP_SWEEP_WINDOWS", 100),
        number("QRP_SWEEP_HOLDS", 100),
    );
    let (_root, view) = world();
    let plan = SweepPlan::new(&query(2..2 + windows, 1..1 + holds)).unwrap();
    let table = Mutex::new(Table::new(&plan, "stamp"));
    let began = std::time::Instant::now();
    let mut last = began;
    run(
        &plan,
        &table,
        &view,
        "stamp",
        &AtomicBool::new(false),
        number("QRP_SWEEP_BLOCK", 1000) as usize,
        &mut |done| {
            if last.elapsed().as_secs() >= 10 {
                last = std::time::Instant::now();
                eprintln!("  {done} of {} after {:?}", plan.total(), began.elapsed());
            }
        },
    )
    .unwrap();
    let took = began.elapsed();
    let rss = |key: &str| {
        std::fs::read_to_string("/proc/self/status")
            .unwrap()
            .lines()
            .find(|line| line.starts_with(key))
            .unwrap_or_default()
            .to_owned()
    };
    let table = table.into_inner().unwrap();
    eprintln!(
        "runs {} in {took:?} ({:.0} runs/s); table {} bytes ({:.0} B/run); {}; {}",
        plan.total(),
        plan.total() as f64 / took.as_secs_f64(),
        table.bytes(),
        table.bytes() as f64 / plan.total() as f64,
        rss("VmHWM"),
        rss("VmRSS"),
    );
}

/// A measurement of a sweep over a long synthetic period (not a check). The bars are 1 minute,
/// Monday to Friday only (1,440 a day), a seeded random walk around 150 yen (steps of at most 0.02
/// yen, pulled back to 150 so the level stays in 140..160); the frame of the query (`m1` `m5` `m15`
/// `h1`) is made from them. The rule is that of `query`: a long when the close is above its mean of
/// `n` bars, held for at most `held` bars. Values: `n` 2.. (QRP_SWEEP_WINDOWS of them), `held` 1..
/// (QRP_SWEEP_HOLDS of them). `QRP_SWEEP_DAYS` (default 365), `QRP_SWEEP_FRAME` (default m1),
/// `QRP_SWEEP_BLOCK` (default 1000).
/// `cargo test --release -p qrp-qql --test fx_sweep -- --ignored --nocapture measured_period`
#[test]
#[ignore = "a measurement, not a check"]
fn measured_period() {
    let number = |key: &str, or: i64| std::env::var(key).map_or(or, |n| n.parse().unwrap());
    let days = number("QRP_SWEEP_DAYS", 365);
    let frame = std::env::var("QRP_SWEEP_FRAME").unwrap_or_else(|_| "m1".into());
    let (windows, holds) = (
        number("QRP_SWEEP_WINDOWS", 10),
        number("QRP_SWEEP_HOLDS", 100),
    );
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let day0 = i64::from(Date::parse("2024-01-01").unwrap().0);
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut step = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % 4001) as f64 / 100_000.0 - 0.02
    };
    let mut level = 150.0_f64;
    let mut bars = Vec::new();
    for day in day0..day0 + days {
        if (day + 3).rem_euclid(7) >= 5 {
            continue; // Saturday, Sunday
        }
        for minute in 0..1440_i64 {
            let open = level;
            level += step() + (150.0 - level) * 0.0005;
            let close = level;
            let (high, low) = (open.max(close) + 0.003, open.min(close) - 0.003);
            bars.push(FxBar {
                open_time: (day * 1440 + minute) * FX_MINUTE_MICROS,
                bid: [open, high, low, close],
                ask: [open + 0.004, high + 0.004, low + 0.004, close + 0.004],
            });
        }
    }
    let mut ingest = plane.ingest().unwrap();
    ingest.add_fx_bars("USD_JPY", &bars).unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    let mut asked = query(2..2 + windows, 1..1 + holds);
    asked["frame"] = json!(frame);
    asked["from"] = json!(Date(day0 as _).to_string());
    asked["to"] = json!(Date((day0 + days) as _).to_string());
    let plan = SweepPlan::new(&asked).unwrap();
    let table = Mutex::new(Table::new(&plan, "stamp"));
    let began = std::time::Instant::now();
    let mut last = began;
    run(
        &plan,
        &table,
        &view,
        "stamp",
        &AtomicBool::new(false),
        number("QRP_SWEEP_BLOCK", 1000) as usize,
        &mut |done| {
            if last.elapsed().as_secs() >= 30 {
                last = std::time::Instant::now();
                eprintln!("  {done} of {} after {:?}", plan.total(), began.elapsed());
            }
        },
    )
    .unwrap();
    let took = began.elapsed();
    let rss = |key: &str| {
        std::fs::read_to_string("/proc/self/status")
            .unwrap()
            .lines()
            .find(|line| line.starts_with(key))
            .unwrap_or_default()
            .to_owned()
    };
    let table = table.into_inner().unwrap();
    let at = plan.columns().iter().position(|c| *c == "trades").unwrap();
    let (first, _) = table.page(0, 50, None).unwrap();
    let trades = first
        .iter()
        .map(|r| r[at].as_f64().unwrap_or(0.0))
        .sum::<f64>()
        / first.len() as f64;
    eprintln!(
        "RESULT days {days} frame {frame} source_bars {} runs {} in {took:?} ({:.1} runs/s, {:.1} ms/run); mean trades of the first runs {trades:.0}; table {} bytes; {}; {}",
        bars.len(),
        plan.total(),
        plan.total() as f64 / took.as_secs_f64(),
        took.as_secs_f64() * 1000.0 / plan.total() as f64,
        table.bytes(),
        rss("VmHWM"),
        rss("VmRSS"),
    );
}

/// The time of the stamp (`SweepPlan::reads_digest`) over a long series of one pair's
/// 1-minute bars (260 weekdays a year; `QRP_DIGEST_YEARS`, 1 by default), read from the files
/// as a resume reads them. `cargo test --release -p qrp-qql --test fx_sweep -- --ignored --nocapture measured_digest`
#[test]
#[ignore = "a measurement, not a check"]
fn measured_digest() {
    let years: i64 = std::env::var("QRP_DIGEST_YEARS").map_or(1, |n| n.parse().unwrap());
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let first = i64::from(Date::parse("2016-01-04").unwrap().0) * 1440 * FX_MINUTE_MICROS;
    let mut ingest = plane.ingest().unwrap();
    let mut written = 0usize;
    for day in 0..years * 260 {
        // Weekdays only: the calendar day of the n-th weekday.
        let at = first + (day / 5 * 7 + day % 5) * 1440 * FX_MINUTE_MICROS;
        let bars: Vec<FxBar> = (0..1440)
            .map(|m: i64| {
                let level = 150.0 + (((day * 1440 + m) as f64) / 97.0).sin() * 0.5;
                FxBar {
                    open_time: at + m * FX_MINUTE_MICROS,
                    bid: [level, level + 0.003, level - 0.003, level],
                    ask: [level + 0.004, level + 0.007, level + 0.001, level + 0.004],
                }
            })
            .collect();
        written += bars.len();
        ingest.add_fx_bars("USD_JPY", &bars).unwrap();
    }
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    let plan = SweepPlan::new(&query(2..7, 1..6)).unwrap();
    for pass in 0..3 {
        let began = std::time::Instant::now();
        let digest = plan.reads_digest(&view).unwrap();
        eprintln!(
            "pass {pass}: {written} bars ({years} years) digest {} in {:?}",
            &digest[..12],
            began.elapsed()
        );
    }
}
