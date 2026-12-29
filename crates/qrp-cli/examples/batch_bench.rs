//! Batch performance bench (docs/spec/verification.md §3.5): generates a synthetic Data
//! Plane through the ingest path (J-Quants-shaped daily bars and master rows via
//! `Ingest::add_daily_bars` / `add_master`, published every `--publish-every` sessions) and
//! runs each case in a child process (this binary re-run with `--child`), so that every
//! case's peak RSS excludes generation and the other cases. Prints one JSON summary on
//! stdout; with `QRP_PROFILE` set, the summary also holds the per-phase times that the
//! child wrote as `QRP_PROFILE` lines.
//!
//! ```text
//! cargo run --release -p qrp-cli --example batch_bench -- \
//!     [--instruments 200] [--sessions 60] [--publish-every 250] [--sets 20] \
//!     [--cases case_b,feature,sweep,strategies,floor,window,build_derived,last_day,
//!      last_day_derived,mid,mid_derived,live,trading,case_b_at_open,trace] [--window 44] [--parallel N] \
//!     [--live-every 100] [--fx-years 4] \
//!     [--root DIR] [--relayout]
//! ```
//!
//! The `fx_sma` case (`src/bench_fx.rs`, what `quantsdig bench` runs) is a moving-average cross over `--fx-years` of
//! synthetic 1-minute bars of one currency pair, kept in a Data Plane of their own
//! (`<root>/bench-fx`, made when it holds none).
//!
//! `--root DIR` keeps the generated Data Plane in DIR, and reuses it when DIR already
//! holds one (then `--instruments`, `--sessions` and `--publish-every` are not used).
//! `--relayout` lays the Data Plane out by calendar month (`DataPlane::relayout`) before
//! the cases run, so that a DIR written by an older build (one segment over every month)
//! is measured before and after. The `window` case is one Strategy Preview over the last
//! `--window` sessions; the summary's `daily_market_segments` says how the Data Plane is
//! laid out. The `sweep` case runs its sets as one sweep (`preview_sets`), as the Service
//! runs `parameter_sets`.
//!
//! The `last_day` and `last_day_derived` cases are the Case B Preview of the last session
//! only, without and with the derived store (docs/spec/data.md §4.8); `build_derived` builds
//! the store for the 5 Strategies (as the daily batch does after a fetch) and must run
//! before `last_day_derived`. The `mid` and `mid_derived` cases are the Case B Preview of
//! the last `--window` sessions (a Preview in the middle of the history: without the store
//! its `wilder_mean` computes from its `start`, the calendar's first session), without and
//! with the store. The cases that write an area report its files' SHA-256
//! (`digest`), so that two builds, or a case with and without the store, are compared.
//!
//! The `live` case (runtime.md §3) runs the `sweep` case as a batch job of a scheduler with
//! `--parallel` rooms (default: this host's parallel limit) and, while it runs, submits
//! today's judgement of the Case B Strategy (`qrp_strategy::judge`, from the derived store:
//! run `build_derived` first) as a live job every `--live-every` milliseconds until the
//! sweep's sets are done. It reports the live jobs' latency from submission to answer (wait
//! included), their time to start (`queued_ms`) and their own time (`compute_ms`) as p50 /
//! p99 / max, the judgement alone before the sweep, whether every judgement is the one made
//! alone, the sweep's time (its sets', as `wall_ms`) and pauses, and its sets' digests
//! (hashed on one other thread); the summary says whether those are the `sweep` case's
//! (`live_sweep_same_as_sweep`) when both ran.
//!
//! The `floor` case is the hand-written floor of `case_b`, `sweep` and `strategies`
//! (design §8; `batch_bench/floor.rs`): per case its phases (`read`, `population`, `nodes`,
//! `write`, `day_loop`) and the SHA-256 of the role and qualification files it wrote. When it
//! runs with those cases, the summary's `over_floor` gives each case's time over its floor
//! (the sets' time, without hashing the areas), per phase when `QRP_PROFILE` is set, and
//! whether the floor's files are the case's (`floor_same_files`).
//!
//! `QRP_BENCH_KEYS=DIR` reads a sealed Data Plane in `--root` (data.md §4.14) with the keys
//! kept as files in DIR (`<home>/keys` of a home sealed under `QRP_DATA_KEYS=file`), to
//! measure the cases over sealed data.
//!
//! The 10-year case of verification.md §3.5.1 is `--instruments 4400 --sessions 2500`
//! (about 1.2 GB of Data Plane). `QRP_WINDOW_BYTES` sets the cases' window budget
//! (`View::set_window_bytes`) to measure other budgets than the default.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Instant;

use qrp_data::peak_rss::peak_rss_bytes;
use qrp_data::{CalendarColumns, DataPlane, Date, Publication};
use qrp_dsl::{ParamValue, Settings};
use qrp_engine::{Costs, Decimal, Sizing};
use qrp_strategy::{
    Definition, PreviewError, PreviewRequest, PreviewSet, Progress, Summary, Threshold, preview,
    preview_sets,
};
use serde_json::{Value, json};

#[path = "batch_bench/floor.rs"]
mod floor;
#[path = "../src/bench_fx.rs"]
mod fx;

const CASES: [&str; 35] = [
    "case_b",
    "feature",
    "sweep",
    "strategies",
    "strategies_shared",
    "floor",
    "trace",
    "window",
    "practice",
    "build_derived",
    "last_day",
    "last_day_derived",
    "mid",
    "mid_derived",
    "live",
    "trading",
    "case_b_at_open",
    "qql",
    "qql_bucket",
    "qql_feature",
    "qql_query",
    "qql_signal",
    "qql_signal_pool",
    "benchmarks",
    "portfolio",
    "portfolio_settings",
    "portfolio_step",
    "portfolio_limits",
    "portfolio_grid",
    "portfolio_s1",
    "portfolio_s1_grid",
    "instruments",
    "instruments_topk",
    "instruments_expected",
    "fx_sma",
];

/// The 5 Strategies' Exits; they share one Entry.
const EXITS: [&str; 5] = [
    "pct_change(stock.close,1)<-0.02",
    "pct_change(stock.close,1)<-0.03",
    "pct_change(stock.close,2)<-0.02",
    "difference(stock.close,1)<-5",
    "pct_change(stock.close,1)>0.05",
];

struct Options {
    instruments: usize,
    sessions: usize,
    publish_every: usize,
    sets: usize,
    cases: Vec<String>,
    window: usize,
    root: Option<PathBuf>,
    relayout: bool,
    child: Option<String>,
    parallel: usize,
    live_every: u64,
    lanes: Option<usize>,
    market_cap: bool,
    fx_years: usize,
}

fn options() -> Options {
    let mut options = Options {
        instruments: 200,
        sessions: 60,
        publish_every: 250,
        sets: 20,
        cases: CASES.iter().map(|c| (*c).to_owned()).collect(),
        window: 44,
        root: None,
        relayout: false,
        child: None,
        parallel: qrp_data::schedule::parallel_limit(),
        live_every: 100,
        lanes: None,
        market_cap: false,
        fx_years: 4,
    };
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        if flag == "--relayout" {
            options.relayout = true;
            continue;
        }
        if flag == "--market-cap" {
            options.market_cap = true;
            continue;
        }
        let value = args
            .next()
            .unwrap_or_else(|| panic!("{flag} needs a value"));
        let number = || -> usize {
            value
                .parse()
                .unwrap_or_else(|_| panic!("{flag} {value} is not a number"))
        };
        match flag.as_str() {
            "--instruments" => options.instruments = number(),
            "--sessions" => options.sessions = number(),
            "--publish-every" => options.publish_every = number(),
            "--sets" => options.sets = number(),
            "--cases" => options.cases = value.split(',').map(str::to_owned).collect(),
            "--window" => options.window = number(),
            "--root" => options.root = Some(value.into()),
            "--child" => options.child = Some(value),
            "--parallel" => options.parallel = number(),
            "--live-every" => options.live_every = number() as u64,
            "--lanes" => options.lanes = Some(number()),
            "--fx-years" => options.fx_years = number(),
            _ => panic!("unknown option {flag}"),
        }
    }
    for case in &options.cases {
        assert!(CASES.contains(&case.as_str()), "unknown case {case}");
    }
    assert!(options.sessions >= 4, "--sessions must be at least 4");
    assert!(options.window >= 2, "--window must be at least 2");
    options
}

fn calendar(sessions: usize) -> Vec<(Date, bool)> {
    let mut day = Date::parse("2024-01-01").unwrap();
    let mut days = Vec::new();
    let mut n = 0;
    while n < sessions {
        // 1970-01-01 was a Thursday; (days + 3) % 7 is 0 on Mondays.
        let session = (day.0 + 3).rem_euclid(7) < 5;
        n += usize::from(session);
        days.push((day, session));
        day = day.next();
    }
    days
}

/// One session's daily bars and master rows: every instrument priced and classified, an
/// adjustment factor of 0.5 now and then, and a budget at which every cell qualifies.
/// One session's `equities/valuation` body: every instrument's market capitalization
/// (millions of yen), but one day in 53 per instrument without one.
fn valuation(instruments: usize, k: usize, session: Date) -> String {
    let mut body = String::with_capacity(instruments * 60);
    body.push_str(r#"{"data":["#);
    for i in (0..instruments).filter(|i| !(i * 7 + k).is_multiple_of(53)) {
        if body.len() > 10 {
            body.push(',');
        }
        let cap = 1_000.0 + (i * 37 % 4_000) as f64 + (k % 17) as f64;
        write!(
            body,
            r#"{{"Date":"{session}","Code":"{:04}0","MktCap":{cap}}}"#,
            1000 + i
        )
        .unwrap();
    }
    body.push_str("]}");
    body
}

fn bodies(instruments: usize, k: usize, session: Date) -> (String, String) {
    let mut bars = String::with_capacity(instruments * 160);
    let mut master = String::with_capacity(instruments * 140);
    bars.push_str(r#"{"data":["#);
    master.push_str(r#"{"data":["#);
    for i in 0..instruments {
        if i > 0 {
            bars.push(',');
            master.push(',');
        }
        let code = format!("{:04}0", 1000 + i);
        // A deterministic, bounded pseudo-random walk.
        let h = ((k as u64).wrapping_mul(2_654_435_761) ^ (i as u64).wrapping_mul(40_503))
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let close = 100.0 + (i % 500) as f64 + ((h >> 40) % 61) as f64 * 0.5;
        let open = close - 0.5;
        let factor = if (i * 31 + k).is_multiple_of(997) {
            "0.5"
        } else {
            "1.0"
        };
        write!(
            bars,
            r#"{{"Date":"{session}","Code":"{code}","O":{open},"H":{close},"L":{open},"C":{close},"Vo":{vo},"Va":{va},"AdjFactor":{factor}}}"#,
            vo = 1000 + i,
            va = (1000 + i) as f64 * close,
        )
        .unwrap();
        write!(
            master,
            r#"{{"Date":"{session}","Code":"{code}","CoName":"x","S33":"{s33:04}","S33Nm":"x","Mkt":"0111","ProdCat":"011"}}"#,
            s33 = 50 + (i % 33) * 50,
        )
        .unwrap();
    }
    bars.push_str("]}");
    master.push_str("]}");
    (bars, master)
}

fn generate(root: &Path, instruments: usize, sessions: usize, every: usize, market_cap: bool) {
    let plane = DataPlane::new(root);
    let days = calendar(sessions);
    let mut ingest = plane.ingest().unwrap();
    let body = format!(
        r#"{{"data":[{}]}}"#,
        days.iter()
            .map(|(d, s)| format!(r#"{{"Date":"{d}","HolDiv":"{}"}}"#, u8::from(*s)))
            .collect::<Vec<_>>()
            .join(",")
    );
    ingest
        .add_calendar(body.as_bytes(), days[0].0, days[days.len() - 1].0)
        .unwrap();
    ingest.publish().unwrap();
    let sessions: Vec<Date> = days.iter().filter(|d| d.1).map(|d| d.0).collect();
    for (c, chunk) in sessions.chunks(every.max(1)).enumerate() {
        let mut ingest = plane.ingest().unwrap();
        for (j, session) in chunk.iter().enumerate() {
            let (bars, master) = bodies(instruments, c * every + j, *session);
            ingest.add_daily_bars(bars.as_bytes()).unwrap();
            ingest.add_master(master.as_bytes()).unwrap();
            if market_cap {
                let body = valuation(instruments, c * every + j, *session);
                ingest.add_valuation(body.as_bytes()).unwrap();
            }
        }
        ingest.publish().unwrap();
    }
}

/// The view a case reads, with the window budget of `QRP_WINDOW_BYTES` when it is set.
fn open_view(root: &Path) -> qrp_data::View {
    let mut view = DataPlane::new(root).open_view().unwrap();
    if let Some(bytes) = std::env::var_os("QRP_WINDOW_BYTES") {
        let bytes = bytes.to_str().and_then(|b| b.parse().ok());
        view.set_window_bytes(bytes.expect("QRP_WINDOW_BYTES is a number of bytes"));
    }
    view
}

/// The SHA-256 of every file of an area, by name. The files are read in blocks of 64 KiB and hashed here (not by
/// an outside `sha256sum`, which a Windows host may not have), so that hashing adds nothing to the case's peak RSS.
fn area_digest(area: &Path) -> Value {
    use sha2::{Digest as _, Sha256};
    use std::io::Read as _;
    let mut paths: Vec<PathBuf> = std::fs::read_dir(area)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    paths.sort();
    let mut digests = serde_json::Map::new();
    let mut block = vec![0u8; 64 << 10];
    for path in &paths {
        let mut file = std::fs::File::open(path).unwrap();
        let mut hasher = Sha256::new();
        loop {
            let n = file.read(&mut block).unwrap();
            if n == 0 {
                break;
            }
            hasher.update(&block[..n]);
        }
        let hash: String = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let name = path.file_name().unwrap().to_string_lossy();
        digests.insert(name.into_owned(), json!(hash));
    }
    Value::Object(digests)
}

/// A digest of a value's Debug text (f64 Debug round-trips), to compare Feature Previews.
fn debug_digest(value: &impl std::fmt::Debug) -> String {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    format!("{value:?}").hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn sessions_of(root: &Path) -> Vec<Date> {
    let view = DataPlane::new(root).open_view().unwrap();
    let mut out = Vec::new();
    for chunk in view.calendar(Date(i32::MIN), Date(i32::MAX)) {
        let columns = CalendarColumns::new(&chunk);
        for (d, division) in columns.session_dates.iter().zip(columns.division.iter()) {
            if *division == 1 || *division == 2 {
                out.push(Date(*d));
            }
        }
    }
    out
}

fn settings() -> Settings {
    Settings {
        target_gross_budget_jpy: 10_000_000,
        minimum_purchasable_lots: 1,
    }
}

/// The RSI-like Case B Entry body over the input named `input`.
fn rsi(input: &str, start: Date) -> String {
    format!("rolling_mean(100*wilder_mean({input}.close,$Day,start=\"{start}T00:00:00+00:00\"),3)")
}

fn request(sessions: &[Date]) -> PreviewRequest {
    PreviewRequest {
        holding: Default::default(),
        from: sessions[2],
        to: sessions[sessions.len() - 1],
        initial_cash: Decimal::from(10_000_000),
        costs: Costs {
            commission_rate: 0.001,
            slippage_bps: 5.0,
            withholding_tax: false,
        },
        settings: settings(),
        sizing: qrp_strategy::providers::TACHIBANA,
        provider: qrp_strategy::providers::Provider::Rate,
        record_volume: false,
    }
}

/// The Case B definition with Exit `exit`.
fn definition(sessions: &[Date], exit: &str) -> Definition {
    Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: "$Day:2\nimport primary jquants.equity.daily as stock".into(),
        filter: None,
        entry: format!("linear_score({},30,70)", rsi("stock", sessions[0])),
        exit: exit.to_owned(),
        exit1: None,
        entry_threshold: Threshold::Value(0.4),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    }
}

/// Runs Strategy Previews of `(Day, exit)` in order; returns each one's milliseconds and
/// fills.
fn previews(root: &Path, runs: &[(i64, &str)]) -> Vec<Value> {
    previews_sized(root, runs, qrp_strategy::providers::TACHIBANA)
}

/// [`previews`] with the BUYs sized as `sizing` says (`case_b_at_open`: the old rule, sizing
/// at the open, to compare the two on the same Data Plane).
fn previews_sized(root: &Path, runs: &[(i64, &str)], sizing: Sizing) -> Vec<Value> {
    let sessions = sessions_of(root);
    let view = open_view(root);
    let request = PreviewRequest {
        holding: Default::default(),
        sizing,
        ..request(&sessions)
    };
    let areas = tempfile::tempdir().unwrap();
    runs.iter()
        .enumerate()
        .map(|(k, (day, exit))| {
            let definition = definition(&sessions, exit);
            let area = areas.path().join(k.to_string());
            let started = Instant::now();
            let summary = preview(
                &view,
                &definition,
                &[("Day", ParamValue::Int(*day))],
                &request,
                &area,
                |_| ControlFlow::Continue(()),
            )
            .unwrap();
            let ms = started.elapsed().as_secs_f64() * 1e3;
            let digest = area_digest(&area);
            std::fs::remove_dir_all(&area).unwrap();
            json!({"day": day, "exit": exit, "ms": ms, "fills": summary.counts.fills, "digest": digest})
        })
        .collect()
}

/// The `trading` case (trading.md §4.1): a Paper Trading of Case B from `case_b`'s start,
/// advanced twice to the last one; the first advance records the last day, the second finds
/// it recorded. Both are the Preview of the whole period plus the journal.
fn resolved(definition: qrp_strategy::Definition) -> qrp_qql::portfolio::Resolved {
    qrp_qql::portfolio::Resolved {
        source: json!({"script": qrp_strategy::script::lift(&definition)}),
        definition,
    }
}

fn trading(root: &Path) -> Value {
    let sessions = sessions_of(root);
    let view = open_view(root);
    let request = request(&sessions);
    let stores = tempfile::tempdir().unwrap();
    let saved = qrp_strategy::StrategyStore::new(stores.path())
        .save(
            None,
            "Case B",
            &qrp_strategy::script::lift(&definition(&sessions, EXITS[0])),
            "2026-10-24T00:00:00Z",
        )
        .unwrap();
    let created = qrp_strategy::TradingStore::new(stores.path())
        .create(|id| qrp_strategy::TradingDefinition {
            trading_id: id.to_owned(),
            strategy_id: saved.strategy_id.clone(),
            version: saved.version,
            parameters: [("Day".to_owned(), json!(2))].into_iter().collect(),
            from: request.from.to_string(),
            initial_cash: request.initial_cash.to_string(),
            commission_rate: request.costs.commission_rate,
            slippage_bps: request.costs.slippage_bps,
            provider: Default::default(),
            settings: qrp_strategy::SettingsRecord::new(request.settings, false, false),
            created_at: "2026-10-24T00:00:00Z".into(),
        })
        .unwrap();
    let advances: Vec<Value> = (0..2)
        .map(|_| {
            let started = Instant::now();
            let advanced = qrp_strategy::advance(
                &view,
                stores.path(),
                &created.trading_id,
                "bench",
                "2026-10-24T00:00:00Z",
            )
            .unwrap();
            let ms = started.elapsed().as_secs_f64() * 1e3;
            json!({"outcome": advanced.outcome, "recorded": advanced.recorded, "ms": ms})
        })
        .collect();
    let area = qrp_strategy::TradingStore::new(stores.path()).area(&created.trading_id);
    json!({"advances": advances, "digest": area_digest(&area)})
}

/// Where a sweep's areas are hashed ([`sweep`]).
#[derive(Clone, Copy, PartialEq)]
enum Hashing {
    /// In `done`, before the next set starts.
    Inline,
    /// On one other thread, in the sets' order, outside the sweep's job (the Service does no
    /// such work): one thread, so that the bench takes no more than the core that the
    /// parallel limit leaves free (runtime.md §3) beside the sweep's and the live jobs'
    /// threads. A thread per set would hash several areas at once when the sets end close
    /// together on several lanes, and take the cores the live jobs run on.
    Aside,
    /// After the sweep, so that `wall_ms` is the sweep's own time also when its sets run on
    /// several lanes.
    After,
}

/// The `(Day, exit)` sets as one sweep (`preview_sets`, as the Service runs
/// `parameter_sets`); returns each set's milliseconds from its start (the shared
/// evaluation is in `shared_ms`), fills and digest, and the sweep's wall time (`wall_ms`;
/// with [`Hashing::Inline`] it includes the hashing). `swept` is set when the sets are done,
/// before the areas hashed aside or after are.
fn sweep(root: &Path, runs: &[(i64, &str)], hashing: Hashing, swept: Option<&AtomicBool>) -> Value {
    struct Sweep<'a> {
        runs: &'a [(i64, &'a str)],
        areas: &'a [PathBuf],
        started: Instant,
        shared_ms: Option<f64>,
        set_started: Instant,
        out: Vec<Value>,
        /// The areas to hash on the [`Hashing::Aside`] thread.
        aside: Option<mpsc::Sender<PathBuf>>,
        after: Option<Vec<PathBuf>>,
    }
    impl Progress for Sweep<'_> {
        fn start(&mut self, _: usize) -> ControlFlow<()> {
            self.shared_ms
                .get_or_insert(self.started.elapsed().as_secs_f64() * 1e3);
            self.set_started = Instant::now();
            ControlFlow::Continue(())
        }

        fn day(&mut self, _: usize, _: qrp_strategy::DayEvent<'_>) -> ControlFlow<()> {
            ControlFlow::Continue(())
        }

        fn done(&mut self, k: usize, result: &Result<Summary, PreviewError>) {
            let ms = self.set_started.elapsed().as_secs_f64() * 1e3;
            let summary = result.as_ref().unwrap();
            let area = &self.areas[k];
            let (day, exit) = self.runs[k];
            let mut run =
                json!({"day": day, "exit": exit, "ms": ms, "fills": summary.counts.fills});
            if let Some(aside) = &mut self.aside {
                let moved = area.with_extension("done");
                std::fs::rename(area, &moved).unwrap();
                aside.send(moved).unwrap();
            } else if let Some(after) = &mut self.after {
                let moved = area.with_extension("done");
                std::fs::rename(area, &moved).unwrap();
                after.push(moved);
            } else {
                run["digest"] = area_digest(area);
                // Each area is removed once its set is done, as the Service keeps only the
                // newest ones.
                std::fs::remove_dir_all(area).unwrap();
            }
            self.out.push(run);
        }
    }
    let sessions = sessions_of(root);
    let view = open_view(root);
    let request = request(&sessions);
    let temporary = tempfile::tempdir().unwrap();
    let definitions: Vec<Definition> = runs
        .iter()
        .map(|(_, exit)| definition(&sessions, exit))
        .collect();
    let parameters: Vec<[(&str, ParamValue); 1]> = runs
        .iter()
        .map(|(day, _)| [("Day", ParamValue::Int(*day))])
        .collect();
    let areas: Vec<PathBuf> = (0..runs.len())
        .map(|k| temporary.path().join(k.to_string()))
        .collect();
    let sets: Vec<PreviewSet<'_>> = (0..runs.len())
        .map(|k| PreviewSet {
            definition: &definitions[k],
            parameters: &parameters[k],
            area: &areas[k],
        })
        .collect();
    let mut progress = Sweep {
        runs,
        areas: &areas,
        started: Instant::now(),
        shared_ms: None,
        set_started: Instant::now(),
        out: Vec::new(),
        aside: None,
        after: (hashing == Hashing::After).then(Vec::new),
    };
    let hashed = (hashing == Hashing::Aside).then(|| {
        let (send, areas) = mpsc::channel::<PathBuf>();
        progress.aside = Some(send);
        std::thread::spawn(move || {
            areas
                .into_iter()
                .map(|moved| {
                    let digest = area_digest(&moved);
                    std::fs::remove_dir_all(&moved).unwrap();
                    digest
                })
                .collect::<Vec<Value>>()
        })
    });
    let started = Instant::now();
    preview_sets(&view, &sets, &request, &mut progress);
    let wall_ms = started.elapsed().as_secs_f64() * 1e3;
    if let Some(swept) = swept {
        swept.store(true, Ordering::Release);
    }
    // The last area is sent: the hashing thread ends once it has hashed it.
    progress.aside = None;
    if let Some(hashed) = hashed {
        for (run, digest) in progress.out.iter_mut().zip(hashed.join().unwrap()) {
            run["digest"] = digest;
        }
    }
    if let Some(after) = progress.after.take() {
        for (run, area) in progress.out.iter_mut().zip(after) {
            run["digest"] = area_digest(&area);
            std::fs::remove_dir_all(&area).unwrap();
        }
    }
    json!({"shared_ms": progress.shared_ms, "wall_ms": wall_ms, "runs": progress.out})
}

/// One Strategy Preview over the last `window` sessions whose rules look back a few
/// sessions only, so that it reads a short date window of every instrument.
fn window(root: &Path, window: usize) -> Value {
    let sessions = sessions_of(root);
    let view = open_view(root);
    let from = sessions[sessions.len().saturating_sub(window)];
    let to = sessions[sessions.len() - 1];
    let request = PreviewRequest {
        holding: Default::default(),
        from,
        to,
        initial_cash: Decimal::from(10_000_000),
        costs: Costs {
            commission_rate: 0.001,
            slippage_bps: 5.0,
            withholding_tax: false,
        },
        settings: settings(),
        sizing: qrp_strategy::providers::TACHIBANA,
        provider: qrp_strategy::providers::Provider::Rate,
        record_volume: false,
    };
    let definition = Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: "import primary jquants.equity.daily as stock".into(),
        filter: None,
        entry: "linear_score(pct_change(stock.close,1),-0.02,0.02)".into(),
        exit: EXITS[0].to_owned(),
        exit1: None,
        entry_threshold: Threshold::Value(0.4),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    };
    let area = tempfile::tempdir().unwrap();
    let started = Instant::now();
    let summary = preview(
        &view,
        &definition,
        &[],
        &request,
        &area.path().join("window"),
        |_| ControlFlow::Continue(()),
    )
    .unwrap();
    let ms = started.elapsed().as_secs_f64() * 1e3;
    let digest = area_digest(&area.path().join("window"));
    json!({"from": from.to_string(), "to": to.to_string(), "ms": ms, "fills": summary.counts.fills, "digest": digest})
}

/// The practice (docs/spec/practice.md) over the last 1, 3 and 12 months (21, 63 and 250
/// sessions, those the Data Plane has): a person who buys the first candidates up to the free
/// slots on each day they are asked, played to its end by re-running from the first day at
/// each question (the replay of stage 1a). Per period: the number of runs, the first, the
/// last and the mean run's milliseconds, the whole play, and one plain Preview of the same
/// period for comparison.
fn practice(root: &Path) -> Value {
    use qrp_strategy::practice::{Decisions, Pick, Step, practice_step};
    let sessions = sessions_of(root);
    let view = open_view(root);
    let definition = Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: "import primary jquants.equity.daily as stock".into(),
        filter: None,
        entry: "linear_score(pct_change(stock.close,1),-0.02,0.02)".into(),
        exit: EXITS[0].to_owned(),
        exit1: None,
        entry_threshold: Threshold::Value(0.4),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    };
    let mut periods = Vec::new();
    for length in [21usize, 63, 250] {
        if sessions.len() <= length {
            continue;
        }
        let request = PreviewRequest {
            holding: qrp_strategy::Holding {
                max_positions: Some(5),
                ..Default::default()
            },
            from: sessions[sessions.len() - length],
            to: sessions[sessions.len() - 1],
            ..request(&sessions)
        };
        let areas = tempfile::tempdir().unwrap();
        let started = Instant::now();
        preview(
            &view,
            &definition,
            &[],
            &request,
            &areas.path().join("plain"),
            |_| ControlFlow::Continue(()),
        )
        .unwrap();
        let plain_ms = started.elapsed().as_secs_f64() * 1e3;
        let mut decisions = Decisions::default();
        let mut runs: Vec<f64> = Vec::new();
        let play = Instant::now();
        let fills = loop {
            let area = areas.path().join(format!("run{}", runs.len()));
            let started = Instant::now();
            let run = practice_step(&view, &definition, &[], &request, &decisions, &area, |_| {
                ControlFlow::Continue(())
            })
            .unwrap();
            runs.push(started.elapsed().as_secs_f64() * 1e3);
            let _ = std::fs::remove_dir_all(&area);
            match run.step {
                Step::Finished(summary) => break summary.counts.fills,
                Step::Question(question) => {
                    let free = question.free_slots.unwrap_or(usize::MAX);
                    let picks = question
                        .candidates
                        .iter()
                        .enumerate()
                        .map(|(k, c)| {
                            let pick = if k < free { Pick::Buy } else { Pick::Pass };
                            (c.instrument_id.clone(), pick)
                        })
                        .collect();
                    decisions.days.insert(question.decision, picks);
                }
            }
        };
        let total_ms = play.elapsed().as_secs_f64() * 1e3;
        periods.push(json!({
            "sessions": length,
            "runs": runs.len(),
            "first_ms": runs[0],
            "last_ms": runs[runs.len() - 1],
            "mean_ms": total_ms / runs.len() as f64,
            "total_ms": total_ms,
            "plain_preview_ms": plain_ms,
            "fills": fills,
        }));
    }
    json!({"periods": periods})
}

/// The Case B Preview of the last `days` sessions, with the derived store or without it.
fn last_days(root: &Path, days: usize, derived: bool) -> Value {
    let sessions = sessions_of(root);
    let mut view = open_view(root);
    if !derived {
        view.set_derived_root(None);
    }
    let last = sessions[sessions.len() - 1];
    let from = sessions[sessions.len().saturating_sub(days.max(1))];
    let request = PreviewRequest {
        holding: Default::default(),
        from,
        to: last,
        ..request(&sessions)
    };
    let area = tempfile::tempdir().unwrap();
    let started = Instant::now();
    let summary = preview(
        &view,
        &definition(&sessions, EXITS[0]),
        &[("Day", ParamValue::Int(2))],
        &request,
        &area.path().join("last_day"),
        |_| ControlFlow::Continue(()),
    )
    .unwrap();
    let ms = started.elapsed().as_secs_f64() * 1e3;
    let digest = area_digest(&area.path().join("last_day"));
    json!({"from": from.to_string(), "to": last.to_string(), "ms": ms, "fills": summary.counts.fills, "digest": digest})
}

/// Brings the derived store up to the view for the 5 Strategies (their declared `$Day`),
/// as the daily batch does after a fetch (one plan for the 5).
fn build_derived(root: &Path) -> Value {
    let sessions = sessions_of(root);
    let view = open_view(root);
    let strategies: Vec<qrp_strategy::Strategy> = EXITS
        .iter()
        .map(|exit| qrp_strategy::Strategy::compile(&definition(&sessions, exit), &[]).unwrap())
        .collect();
    let items: Vec<qrp_dsl::derived::Item<'_>> = strategies
        .iter()
        .enumerate()
        .map(|(k, strategy)| qrp_dsl::derived::Item {
            name: k.to_string(),
            programs: vec![&strategy.entry, &strategy.exit],
        })
        .collect();
    let options = qrp_dsl::derived::Options {
        now: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
        free_bytes: u64::MAX,
        min_free_bytes: 0,
    };
    let started = Instant::now();
    let report = qrp_dsl::derived::update(&view, &items, &options).unwrap();
    let ms = started.elapsed().as_secs_f64() * 1e3;
    // What the store holds after the batch, whatever the batch reported: an item left
    // behind computes the days before its period again (`mid_derived` would not resume).
    let behind = qrp_dsl::derived::standing(&view, &items).unwrap().behind;
    json!({
        "ms": ms,
        "behind": behind,
        "outcomes": report.items.iter().map(|i| format!("{} {}ms", i.outcome, i.ms)).collect::<Vec<_>>(),
        "bytes": report.size.bytes,
        "nodes": report.size.nodes,
    })
}

fn feature(root: &Path) -> Value {
    let sessions = sessions_of(root);
    let view = open_view(root);
    let source = format!(
        "$Day:2\ninput primary c: equity_bar\n{}",
        rsi("c", sessions[0])
    );
    let program = qrp_feature::compile(&source, &[], &qrp_dsl::expand::NoFeatures)
        .unwrap()
        .program;
    let preview = qrp_feature::preview(
        &view,
        &program,
        &qrp_feature::PreviewRequest {
            from: sessions[2],
            to: sessions[sessions.len() - 1],
            target: qrp_feature::Target::Instrument("JP_1000".into()),
        },
    )
    .unwrap();
    json!({"points": preview.points.len(), "digest": debug_digest(&preview)})
}

/// The QQL search of the select5y study over the whole period after a 250-session warm-up:
/// 8 features' daily IC and its non-overlapping t against the 20-day excess return, by
/// year (`qql`), or one feature's quintile means by year (`qql_bucket`).
fn qql(root: &Path, bucket: bool) -> Value {
    let sessions = sessions_of(root);
    let mut view = open_view(root);
    let features = [
        ("near", "s.adj_close / rolling_max(s.adj_close, 250) - 1"),
        ("vol20", "rolling_std(pct_change(s.adj_close, 1), 20)"),
        ("vol60", "rolling_std(pct_change(s.adj_close, 1), 60)"),
        ("price", "s.close"),
        ("turnover20", "rolling_mean(s.turnover, 20)"),
        ("ret20", "pct_change(s.adj_close, 20)"),
        ("ret60", "pct_change(s.adj_close, 60)"),
        ("ret120", "pct_change(s.adj_close, 120)"),
    ];
    let lets: serde_json::Map<String, Value> = features
        .iter()
        .map(|(n, e)| ((*n).to_owned(), json!(e)))
        .collect();
    let mut agg = serde_json::Map::new();
    let group_by = if bucket {
        agg.insert("q".into(), json!("daily_mean(xr)"));
        agg.insert("n".into(), json!("count()"));
        json!(["bucket(near, 5)", "year(date)"])
    } else {
        for (name, _) in features {
            agg.insert(
                format!("ic_{name}"),
                json!(format!("rank_corr({name}, xr)")),
            );
            agg.insert(
                format!("t_{name}"),
                json!(format!("t_nonoverlap(rank_corr({name}, xr), 20)")),
            );
        }
        json!(["year(date)"])
    };
    let query = json!({
        "kind": "search",
        "period": {"from": sessions[250].to_string(), "to": sessions[sessions.len() - 21].to_string()},
        "let": lets,
        "measure": {"xr": "fwd_excess(20)"},
        "group_by": group_by,
        "agg": agg,
    });
    let search = qrp_qql::compile(&query, &qrp_dsl::expand::NoFeatures).unwrap();
    let output = qrp_qql::run(&mut view, None, &search).unwrap();
    json!({
        "total_rows": output.total_rows,
        "groups": output.total_groups,
        "digest": qrp_qql::digest(&json!(output.rows)),
    })
}

/// The `feature` template over the whole period after a 250-session warm-up: 10 features'
/// IC, t and quintile means against the 20-day excess return, overall and by year (21
/// tables from one evaluation).
fn qql_feature(root: &Path) -> Value {
    let sessions = sessions_of(root);
    let mut view = open_view(root);
    let query = json!({
        "kind": "feature",
        "period": {"from": sessions[250].to_string(), "to": sessions[sessions.len() - 21].to_string()},
        "features": {
            "near": "s.adj_close / rolling_max(s.adj_close, 250) - 1",
            "vol20": "rolling_std(pct_change(s.adj_close, 1), 20)",
            "vol60": "rolling_std(pct_change(s.adj_close, 1), 60)",
            "price": "s.close",
            "turnover20": "rolling_mean(s.turnover, 20)",
            "ret5": "pct_change(s.adj_close, 5)",
            "ret20": "pct_change(s.adj_close, 20)",
            "ret60": "pct_change(s.adj_close, 60)",
            "ret120": "pct_change(s.adj_close, 120)",
            "gap": "s.adj_open / lag(s.adj_close, 1) - 1",
        },
        "horizon": 20,
        "by": ["year(date)"],
    });
    let search = qrp_qql::compile(&query, &qrp_dsl::expand::NoFeatures).unwrap();
    let output = qrp_qql::run(&mut view, None, &search).unwrap();
    json!({
        "total_rows": output.total_rows,
        "tables": output.tables.len(),
        "digest": qrp_qql::digest(&json!([output.rows, output.tables])),
    })
}

/// A search (or template) read from the file `QRP_BENCH_QUERY`, over the whole period after
/// a 250-session warm-up when it names no period (its horizon's sessions are left at the end).
fn qql_query(root: &Path) -> Value {
    let sessions = sessions_of(root);
    let mut view = open_view(root);
    let path = std::env::var("QRP_BENCH_QUERY").expect("QRP_BENCH_QUERY: the query's file");
    let mut query: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    if query.get("period").is_none() {
        query["period"] = json!({"from": sessions[250].to_string(), "to": sessions[sessions.len() - 250].to_string()});
    }
    let search = qrp_qql::compile(&query, &qrp_dsl::expand::NoFeatures).unwrap();
    let output = qrp_qql::run(&mut view, None, &search).unwrap();
    json!({
        "total_rows": output.total_rows,
        "tables": output.tables.len(),
        "digest": qrp_qql::digest(&json!([output.rows, output.tables])),
    })
}

/// What the `portfolio` cases vary.
#[derive(PartialEq)]
enum Axis {
    Cashes,
    Settings,
    Step,
    Limits,
    Grid,
}

/// Adds an axis of one option that holds the runs to at most `slots` instruments.
fn add_slots(query: &mut Value, slots: u32) {
    let axis = json!({"name": "slots", "patches": {"slots": {"max_positions": slots}}});
    match query["vary"].as_array_mut() {
        Some(axes) => axes.push(axis),
        None => query["vary"] = json!([axis]),
    }
}

/// QQL `portfolio`: Case B as an account over 245-session windows starting each month,
/// from two initial cashes, with `compare`; `portfolio_settings` from one cash under 4
/// Settings (minimum lots 1, 2, 5 and 10 of a 1,000,000-yen budget) instead;
/// `portfolio_step` with windows every 5 sessions instead of monthly; `portfolio_limits`
/// from one cash under 2 limits on the positions (5 and 10); `portfolio_grid` from one cash
/// for `Day` 2, 3 and 4 (a parameter set's roles each). `digest` is over the
/// rows and the comparison.
fn portfolio(root: &Path, axis: Axis) -> Value {
    let sessions = sessions_of(root);
    let mut view = open_view(root);
    let mut query = json!({
        "kind": "portfolio",
        "strategy": {"id": "case_b", "version": 1},
        "parameters": {"Day": 2},
        "period": {"from": sessions[2].to_string(), "to": sessions[sessions.len() - 1].to_string()},
        "windows": {"sessions": 245},
        "initial_cash": 1_000_000,
        "vary": [{"name": "cash", "patches": {
            "a": {"initial_cash": 10_000_000},
            "b": {"initial_cash": 1_000_000},
        }}],
        "commission_rate": 0.001,
        "slippage_bps": 5.0,
        "compare": true,
    });
    if axis == Axis::Grid {
        query["vary"] = json!([{"name": "Day", "parameter": "Day", "values": [2, 3, 4]}]);
    }
    if axis == Axis::Limits {
        query["vary"] = json!([{"name": "limit", "patches": {
            "a": {"max_positions": 5},
            "b": {"max_positions": 10},
        }}]);
    }
    if axis == Axis::Step {
        query["windows"]["step_sessions"] = json!(5);
    }
    if axis == Axis::Settings {
        let lots = |lots: u64| json!({"settings": {"target_gross_budget_jpy": 1_000_000, "minimum_purchasable_lots": lots}});
        query["vary"] = json!([{"name": "lots", "patches": {
            "a": lots(1), "b": lots(2), "c": lots(5), "d": lots(10),
        }}]);
    }
    // The Strategy holds no limit: the runs that do not vary it hold up to 10.
    if axis != Axis::Limits {
        add_slots(&mut query, 10);
    }
    let definition = definition(&sessions, EXITS[0]);
    let portfolio =
        qrp_qql::portfolio::compile(&query, &|_| Ok(resolved(definition.clone()))).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let started = Instant::now();
    let out = qrp_qql::portfolio::run(
        &mut view,
        Some(&settings()),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap();
    let ms = started.elapsed().as_secs_f64() * 1e3;
    json!({
        "ms": ms,
        "windows": out["windows"],
        "median": out["runs"][0]["total_return"]["median"],
        "parted": out["compare"][0]["parted"],
        "digest": qrp_qql::digest(&json!([out["rows"], out["compare"]])),
    })
}

/// QQL `instruments`: a 52-week-high Entry with a 20-day mean Exit on every instrument alone
/// over the period after a 250-session warm-up (`digest` is over the result). With `rooms`
/// (the `instruments_topk` case): the top-3 cut with 8 random seeds, run as a Batch job of a
/// scheduler with that many rooms, so that the seeds may follow on the free rooms.
fn instruments(root: &Path, rooms: Option<usize>) -> Value {
    let sessions = sessions_of(root);
    let mut view = open_view(root);
    let definition = Definition {
        chart_reads: Vec::new(),
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: "import primary jquants.equity.daily as s".into(),
        filter: None,
        entry: "rank(s.adj_close / rolling_max(s.adj_close, 250))".into(),
        exit: "".into(),
        exit_held: Some("s.close < rolling_mean(s.adj_close, 20) * s.close / s.adj_close | position.bars_held >= 39".into()),
        exit1: None,
        entry_threshold: Threshold::Value(0.8),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    };
    let mut query = json!({
        "kind": "instruments",
        "strategy": {"id": "x", "version": 1},
        "period": {"from": sessions[250].to_string(), "to": sessions[sessions.len() - 1].to_string()},
        "commission_rate": 0.0,
        "slippage_bps": 0.0,
    });
    if rooms.is_some() {
        query["top_k"] = json!({"k": 3});
    }
    let instruments =
        qrp_qql::instruments::compile(&query, &|_| Ok(resolved(definition.clone()))).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let started = Instant::now();
    let run = |view: &mut qrp_data::View| {
        qrp_qql::instruments::run(view, &instruments, &scratch.path().join("run")).unwrap()
    };
    let out = match rooms {
        None => run(&mut view),
        Some(rooms) => {
            use qrp_data::schedule::{Priority, Scheduler, Weight};
            let ticket = Scheduler::new(rooms).submit(Priority::Batch, Weight::Heavy);
            ticket.run(|_| run(&mut view)).unwrap()
        }
    };
    let ms = started.elapsed().as_secs_f64() * 1e3;
    json!({
        "ms": ms,
        "traded": out["instruments"]["traded"],
        "trades": out["trades"]["total"],
        "digest": qrp_qql::digest(&out),
    })
}

/// The screen's trace of one instrument (`/api/strategies/preview/trace`, with `parts`): the
/// QQL `instruments` with `expected`: an Entry of a Condition that holds on some days, ranked,
/// with an Exit of the position alone (a profit target and a holding limit), followed for
/// the strategy's own buy (`top: 1`) and then for every candidate of its decision days
/// (`digest` is over the result).
fn instruments_expected(root: &Path) -> Value {
    let sessions = sessions_of(root);
    let mut view = open_view(root);
    let definition = Definition {
        chart_reads: Vec::new(),
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: "import primary jquants.equity.daily as s".into(),
        filter: Some("s.adj_close / lag(s.adj_close, 5) > 1.01".into()),
        entry: "rank(s.adj_close / rolling_max(s.adj_close, 250))".into(),
        exit: "".into(),
        exit_held: Some("s.close > position.entry_price * 1.10 | position.bars_held >= 15".into()),
        exit1: None,
        entry_threshold: Threshold::Value(0.0),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    };
    let query = json!({
        "kind": "instruments",
        "strategy": {"id": "x", "version": 1},
        "period": {"from": sessions[250].to_string(), "to": sessions[sessions.len() - 1].to_string()},
        "commission_rate": 0.0,
        "slippage_bps": 30.0,
        "top": 1,
        "expected": {"exclude_held": true},
    });
    let instruments =
        qrp_qql::instruments::compile(&query, &|_| Ok(resolved(definition.clone()))).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let started = Instant::now();
    let out =
        qrp_qql::instruments::run(&mut view, &instruments, &scratch.path().join("run")).unwrap();
    let ms = started.elapsed().as_secs_f64() * 1e3;
    json!({
        "ms": ms,
        "traded": out["instruments"]["traded"],
        "trades": out["trades"]["total"],
        "expected_trades": out["expected"]["expected"]["trades"],
        "digest": qrp_qql::digest(&out),
    })
}

/// Entry and Exit run on one instrument alone, asked for 3 instruments in turn over the period
/// after a 250-session warm-up, for an Entry that ranks the instruments among each other
/// (`ranked`) and one that reads no other instrument. Per instrument the milliseconds (each
/// call evaluates the roles over every instrument again).
fn trace(root: &Path) -> Value {
    let sessions = sessions_of(root);
    let mut view = open_view(root);
    let ids: Vec<String> = view.instrument_ids().take(3).map(str::to_owned).collect();
    let mut out = serde_json::Map::new();
    for (name, entry) in [
        (
            "ranked",
            "rank(s.adj_close / rolling_max(s.adj_close, 250))",
        ),
        (
            "alone",
            "clip(s.adj_close / rolling_max(s.adj_close, 250), 0, 1)",
        ),
    ] {
        let definition = Definition {
            chart_reads: Vec::new(),
            selection: None,
            exit_signal: None,
            exit_threshold: None,
            declarations: "import primary jquants.equity.daily as s".into(),
            filter: None,
            entry: entry.into(),
            exit: "".into(),
            exit_held: Some("s.close < rolling_mean(s.adj_close, 20) * s.close / s.adj_close | position.bars_held >= 39".into()),
            exit1: None,
            entry_threshold: Threshold::Value(0.8),
            exit1_ratio: None,
            exit_more_ratios: Vec::new(),
        };
        let query = json!({
            "kind": "instruments",
            "strategy": {"id": "x", "version": 1},
            "period": {"from": sessions[250].to_string(), "to": sessions[sessions.len() - 1].to_string()},
            "commission_rate": 0.0,
            "slippage_bps": 0.0,
            "top": 1,
        });
        let instruments =
            qrp_qql::instruments::compile(&query, &|_| Ok(resolved(definition.clone()))).unwrap();
        let mut ms = Vec::new();
        for id in &ids {
            let started = Instant::now();
            qrp_qql::instruments::trace_with_parts(&mut view, &instruments, id).unwrap();
            ms.push(started.elapsed().as_secs_f64() * 1e3);
        }
        out.insert(name.into(), json!(ms));
    }
    Value::Object(out)
}

/// The shape of the research's s1 (2026-10-25: cross-sectional ranks of the 52-week high's
/// nearness, the 60-day volatility and the size in the Filter, the 2σ breakout, a two-stage
/// Exit), with the market cap (the turnover in its place when the data has none:
/// `--market-cap` generates it) and the band's multiplier `$k`, over the last 242 sessions
/// as one window; `grid`: 5 multipliers.
fn portfolio_s1(root: &Path, grid: bool) -> Value {
    let sessions = sessions_of(root);
    let mut view = open_view(root);
    let first = view.instrument_ids().next().unwrap_or_default().to_owned();
    let size = if !view
        .daily_valuation(&[&first], Date(i32::MIN), Date(i32::MAX))
        .is_empty()
    {
        "s.market_cap"
    } else {
        "s.turnover"
    };
    let band = "rolling_mean(s.adj_close, 20) + $k * rolling_std(s.adj_close, 20)";
    let vol = "rank(rolling_std(pct_change(s.adj_close, 1), 60))";
    let definition = Definition {
        chart_reads: Vec::new(),
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: "$k:2.0\nimport primary jquants.equity.daily as s\nsnapshot mid = rolling_mean(s.adj_close, 20) * s.close / s.adj_close".into(),
        filter: Some(format!(
            "rank(s.adj_close / rolling_max(s.adj_close, 250)) > 0.2 & {vol} > 0.2 & {vol} <= 0.8 & (sum(lag({size}, 20) * pct_change(s.adj_close, 20)) / sum(lag({size}, 20)) > 0 | rank({size}) > 0.7) & (s.adj_close > {band}) & (lag(s.adj_close, 1) <= lag({band}, 1))"
        )),
        entry: format!("0.99995 * rank(s.adj_close / rolling_max(s.adj_close, 250)) + 0.00005 * rank({size})"),
        exit: "".into(),
        exit_held: Some("position.stage == 0 & s.close < position.snap.mid | position.stage == 1 & s.close < rolling_mean(s.adj_close, 20) * s.close / s.adj_close | position.bars_held >= 39".into()),
        exit1: Some("s.close >= position.entry_price * 3 - position.snap.mid * 2".into()),
        entry_threshold: Threshold::Value(0.0),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    };
    let mut query = json!({
        "kind": "portfolio",
        "strategy": {"id": "s1", "version": 2},
        "parameters": {"k": 2},
        "period": {"from": sessions[sessions.len() - 242].to_string(), "to": sessions[sessions.len() - 1].to_string()},
        "windows": {"sessions": 242, "step_sessions": 242},
        "initial_cash": 1_000_000,
        "commission_rate": 0.0,
        "slippage_bps": 0.0,
    });
    if grid {
        query["vary"] =
            json!([{"name": "k", "parameter": "k", "values": [1.5, 1.75, 2, 2.25, 2.5]}]);
    }
    // The Strategy holds no limit: the run holds up to 10.
    add_slots(&mut query, 10);
    let portfolio =
        qrp_qql::portfolio::compile(&query, &|_| Ok(resolved(definition.clone()))).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let started = Instant::now();
    let out = qrp_qql::portfolio::run(
        &mut view,
        Some(&settings()),
        &portfolio,
        &scratch.path().join("run"),
    )
    .unwrap();
    let ms = started.elapsed().as_secs_f64() * 1e3;
    json!({
        "ms": ms,
        "runs": out["runs"].as_array().unwrap().len(),
        "median": out["runs"][0]["total_return"]["median"],
        "digest": qrp_qql::digest(&json!(out["rows"])),
    })
}

/// The `condition` template over the whole period after a 250-session warm-up: the 2σ
/// breakout near the 52-week high, held by 5 exits, against 20 draws of the same count
/// from the screen on the same day (and, `qql_signal_pool`, against the screen's whole
/// pool), overall and by year.
fn qql_signal(root: &Path, pool: bool) -> Value {
    let sessions = sessions_of(root);
    let mut view = open_view(root);
    let band = "rolling_mean(s.adj_close, 20) + 2 * rolling_std(s.adj_close, 20)";
    let query = json!({
        "kind": "condition",
        "period": {"from": sessions[250].to_string(), "to": sessions[sessions.len() - 41].to_string()},
        "let": {"band": band},
        "screen": "rank(s.adj_close / rolling_max(s.adj_close, 250)) > 0.2",
        "condition": "s.adj_close > band & lag(s.adj_close, 1) <= lag(band, 1)",
        "exits": {
            "t20": {"exit_held": "position.bars_held >= 19", "horizon": 21},
            "mid": {"exit_held": "s.adj_close < rolling_mean(s.adj_close, 20) | position.bars_held >= 19", "horizon": 21},
            "stop8": {"exit_held": "s.close < position.entry_price * 0.92 | position.bars_held >= 19", "horizon": 21},
            "t2": {
                "declarations": "import primary jquants.equity.daily as s\nsnapshot mid = rolling_mean(s.adj_close, 20) * s.close / s.adj_close",
                "exit_held": "position.stage == 0 & s.close < position.snap.mid | position.stage == 1 & s.adj_close < rolling_mean(s.adj_close, 20) | position.bars_held >= 39",
                "exit1": "s.close >= position.entry_price * 3 - position.snap.mid * 2",
                "horizon": 41,
            },
            "trail": {"exit_held": "s.close < position.high_since_entry * 0.9 | position.bars_held >= 39", "horizon": 41},
        },
        "seeds": 20,
        "pool": pool,
        "by": ["year(date)"],
    });
    let search = qrp_qql::compile(&query, &qrp_dsl::expand::NoFeatures).unwrap();
    let output = qrp_qql::run(&mut view, None, &search).unwrap();
    json!({
        "total_rows": output.total_rows,
        "columns": output.columns.len(),
        "digest": qrp_qql::digest(&json!([output.rows, output.tables])),
    })
}

/// QQL's benchmarks built over the whole period into a fresh derived store (budget 1,000,000
/// yen, 1 lot), then read back up to date as a search reads them (`read_ms`).
fn benchmarks(root: &Path) -> Value {
    let store = tempfile::tempdir().unwrap();
    let mut view = open_view(root);
    view.set_derived_root(Some(store.path().to_owned()));
    let settings = qrp_dsl::Settings {
        target_gross_budget_jpy: 1_000_000,
        minimum_purchasable_lots: 1,
    };
    let report = qrp_qql::benchmark::update(&mut view, Some(&settings)).unwrap();
    let started = Instant::now();
    let levels =
        qrp_qql::benchmark::levels(&mut view, Some(&settings), qrp_dsl::Restriction::ALL).unwrap();
    let read_ms = started.elapsed().as_secs_f64() * 1000.0;
    let bits: Vec<u64> = levels
        .series
        .iter()
        .chain(&levels.overnight)
        .flat_map(|s| s.iter().map(|v| v.to_bits()))
        .collect();
    // The daily batch's case: the files lack the last session.
    for entry in std::fs::read_dir(store.path().join("benchmarks")).unwrap() {
        let path = entry.unwrap().path();
        let mut bytes = std::fs::read(&path).unwrap();
        let len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        let at = 12 + len;
        let days = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        bytes[at..at + 4].copy_from_slice(&(days - 1).to_le_bytes());
        // One day: its date and the file's four values.
        bytes.truncate(bytes.len() - (4 + 4 * 8));
        std::fs::write(&path, bytes).unwrap();
    }
    let started = Instant::now();
    let appended = qrp_qql::benchmark::update(&mut view, Some(&settings)).unwrap();
    let append_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert!(appended.parts.iter().all(|p| p.computed == 1));
    let again =
        qrp_qql::benchmark::levels(&mut view, Some(&settings), qrp_dsl::Restriction::ALL).unwrap();
    let again: Vec<u64> = again
        .series
        .iter()
        .chain(&again.overnight)
        .flat_map(|s| s.iter().map(|v| v.to_bits()))
        .collect();
    assert_eq!(again, bits, "the appended day is the built one");
    json!({
        "computed": report.parts.iter().map(|p| p.computed).collect::<Vec<_>>(),
        "read_ms": read_ms,
        "append_ms": append_ms,
        "digest": qrp_qql::digest(&json!(bits)),
    })
}

/// The floor of the `case_b`, `sweep` and `strategies` cases ([`floor::run`]): their sets
/// as `(Day, exit rule)`, each case's floor in its own directory, with the SHA-256 of the
/// files of each set's roles named as the area names them.
fn floor(root: &Path, sets: usize) -> Value {
    let sessions = sessions_of(root);
    let view = DataPlane::new(root).open_view().unwrap();
    let shapes: [(&str, Vec<(usize, usize)>); 3] = [
        ("case_b", vec![(2, 0)]),
        ("sweep", (0..sets).map(|s| (2 + s * 3, 0)).collect()),
        ("strategies", (0..EXITS.len()).map(|r| (2, r)).collect()),
    ];
    let mut out = serde_json::Map::new();
    for (case, sets) in shapes {
        let dir = tempfile::tempdir().unwrap();
        let mut report = floor::run(&view, &sessions, &sets, dir.path());
        let digests = area_digest(dir.path());
        let files: Vec<Value> = sets
            .iter()
            .map(|(day, rule)| {
                json!({
                    "entry.values": digests[format!("entry{day}.values")],
                    "entry.reasons": digests[format!("entry{day}.reasons")],
                    "exit.values": digests[format!("exit{rule}.values")],
                    "exit.reasons": digests[format!("exit{rule}.reasons")],
                    "qualification.bin": digests["qualification.bin"],
                })
            })
            .collect();
        report["files"] = json!(files);
        out.insert(case.to_owned(), report);
    }
    Value::Object(out)
}

/// Today's judgement of the Case B Strategy (`$Day` = 2, as the derived store holds it);
/// returns its milliseconds (view opening included) and the judgement's digest.
fn judge_once(root: &Path, definition: &Definition) -> (f64, String) {
    let started = Instant::now();
    let view = open_view(root);
    let area = tempfile::tempdir().unwrap();
    let judgement =
        qrp_strategy::judge(&view, definition, &[], settings(), None, area.path()).unwrap();
    let ms = started.elapsed().as_secs_f64() * 1e3;
    (ms, debug_digest(&judgement))
}

/// p50, p99 and max of `values` (milliseconds).
fn percentiles(values: &[f64]) -> Value {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let at =
        |q: f64| sorted[((q * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len()) - 1];
    json!({"n": sorted.len(), "p50": at(0.5), "p99": at(0.99), "max": at(1.0)})
}

/// The `sweep` case as a batch job, with a live judgement submitted every `every_ms`
/// while it runs (see the module).
fn live(root: &Path, sets: usize, parallel: usize, every_ms: u64) -> Value {
    use qrp_data::schedule::{Priority, Scheduler, Weight};
    let sessions = sessions_of(root);
    let definition = definition(&sessions, EXITS[0]);
    let alone: Vec<(f64, String)> = (0..5).map(|_| judge_once(root, &definition)).collect();
    let expected = alone[0].1.clone();
    let runs: Vec<(i64, &'static str)> = (0..sets).map(|s| (2 + s as i64 * 3, EXITS[0])).collect();
    // The same sweep with no live job, for its time (its sets', without the hashing).
    let sweep_alone_ms = sweep(root, &runs, Hashing::Aside, None)["wall_ms"]
        .as_f64()
        .unwrap();
    let scheduler = Scheduler::new(parallel);
    let batch = scheduler.submit(Priority::Batch, Weight::Heavy);
    let sweep_root = root.to_owned();
    // Judgements are submitted while the sweep's sets run (not while their last areas are
    // hashed).
    let done = Arc::new(AtomicBool::new(false));
    let swept = {
        let done = Arc::clone(&done);
        std::thread::spawn(move || {
            batch
                .run(|job| {
                    let detail = sweep(&sweep_root, &runs, Hashing::Aside, Some(&done));
                    let ms = detail["wall_ms"].as_f64().unwrap();
                    (detail, ms, job.paused())
                })
                .unwrap()
        })
    };
    let (mut latencies, mut computes, mut queued) = (Vec::new(), Vec::new(), Vec::new());
    let mut different = 0;
    while !done.load(Ordering::Acquire) && !swept.is_finished() {
        let submitted = Instant::now();
        let ticket = scheduler.submit(Priority::Live, Weight::Light);
        let (compute, digest, waited) = ticket
            .run(|job| {
                let (ms, digest) = judge_once(root, &definition);
                (ms, digest, job.queued())
            })
            .unwrap();
        latencies.push(submitted.elapsed().as_secs_f64() * 1e3);
        computes.push(compute);
        queued.push(waited.as_secs_f64() * 1e3);
        different += usize::from(digest != expected);
        std::thread::sleep(std::time::Duration::from_millis(every_ms));
    }
    let (detail, sweep_ms, paused) = swept.join().unwrap();
    json!({
        "parallel": parallel,
        "live_every_ms": every_ms,
        "alone_ms": alone.iter().map(|a| a.0).collect::<Vec<_>>(),
        "latency_ms": percentiles(&latencies),
        "compute_ms": percentiles(&computes),
        "queued_ms": percentiles(&queued),
        "judgements_different_from_alone": different,
        "sweep_alone_ms": sweep_alone_ms,
        "sweep_ms": sweep_ms,
        "sweep_paused_ms": paused.as_secs_f64() * 1e3,
        "sweep": detail,
    })
}

/// Runs one case in this process and prints `QRP_BENCH <json>`. With `--lanes N`, the
/// case runs as the batch job of a scheduler with N rooms, so that its work may take N
/// lanes ([`qrp_data::schedule::lanes`]), and a sweep's areas are hashed after it.
fn child(case: &str, root: &Path, options: &Options) {
    let started = Instant::now();
    let detail = match options.lanes {
        None => case_detail(case, root, options, Hashing::Inline),
        Some(lanes) => {
            use qrp_data::schedule::{Priority, Scheduler, Weight};
            let scheduler = Scheduler::new(lanes);
            let job = scheduler.submit(Priority::Batch, Weight::Heavy);
            let mut detail = job
                .run(|_| case_detail(case, root, options, Hashing::After))
                .unwrap();
            detail["lanes"] = json!(lanes);
            detail
        }
    };
    let ms = started.elapsed().as_secs_f64() * 1e3;
    let result = json!({
        "ms": ms,
        "peak_rss_bytes": peak_rss_bytes().unwrap(),
        "decrypted_bytes": qrp_data::sealed::decrypted_bytes(),
        "detail": detail,
    });
    println!("QRP_BENCH {result}");
}

fn case_detail(case: &str, root: &Path, options: &Options, hashing: Hashing) -> Value {
    let (sets, window_sessions) = (options.sets, options.window);
    match case {
        "case_b" => json!({"runs": previews(root, &[(2, EXITS[0])])}),
        "case_b_at_open" => json!({"runs": previews_sized(root, &[(2, EXITS[0])], Sizing::AtOpen)}),
        "feature" => feature(root),
        "sweep" => {
            let runs: Vec<(i64, &str)> = (0..sets).map(|s| (2 + s as i64 * 3, EXITS[0])).collect();
            sweep(root, &runs, hashing, None)
        }
        "strategies" => {
            let runs: Vec<(i64, &str)> = EXITS.iter().map(|exit| (2, *exit)).collect();
            json!({"runs": previews(root, &runs)})
        }
        "strategies_shared" => {
            let runs: Vec<(i64, &str)> = EXITS.iter().map(|exit| (2, *exit)).collect();
            sweep(root, &runs, hashing, None)
        }
        "floor" => floor(root, sets),
        "window" => window(root, window_sessions),
        "trace" => trace(root),
        "practice" => practice(root),
        "build_derived" => build_derived(root),
        "last_day" => last_days(root, 1, false),
        "last_day_derived" => last_days(root, 1, true),
        "mid" => last_days(root, window_sessions, false),
        "mid_derived" => last_days(root, window_sessions, true),
        "live" => live(root, sets, options.parallel, options.live_every),
        "trading" => trading(root),
        "qql" => qql(root, false),
        "qql_bucket" => qql(root, true),
        "qql_feature" => qql_feature(root),
        "qql_query" => qql_query(root),
        "qql_signal" => qql_signal(root, false),
        "qql_signal_pool" => qql_signal(root, true),
        "benchmarks" => benchmarks(root),
        "portfolio" => portfolio(root, Axis::Cashes),
        "portfolio_settings" => portfolio(root, Axis::Settings),
        "portfolio_step" => portfolio(root, Axis::Step),
        "portfolio_limits" => portfolio(root, Axis::Limits),
        "portfolio_grid" => portfolio(root, Axis::Grid),
        "portfolio_s1" => portfolio_s1(root, false),
        "portfolio_s1_grid" => portfolio_s1(root, true),
        "instruments" => instruments(root, None),
        "instruments_topk" => instruments(root, Some(options.parallel)),
        "instruments_expected" => instruments_expected(root),
        "fx_sma" => fx::sma(
            &root.join("bench-fx"),
            fx::NAME,
            options.fx_years,
            fx::Sizes::default(),
            &mut |step| match step {
                fx::Step::Bars(made) => eprintln!("fx_sma: {made} bars made"),
                fx::Step::Run { n, of, ms } => eprintln!("fx_sma: run {n} of {of}: {ms:.0} ms"),
            },
        )
        .unwrap(),
        _ => unreachable!(),
    }
}

/// A Data Plane written before views recorded their lineage gets one (the derived store is
/// not used without it) by publishing one non-session calendar day after the calendar's
/// last day, which changes no value of the cases.
fn give_lineage(root: &Path) {
    let plane = DataPlane::new(root);
    if plane.open_view().unwrap().lineage().is_some() {
        return;
    }
    let mut last = Date(i32::MIN);
    for chunk in plane
        .open_view()
        .unwrap()
        .calendar(Date(i32::MIN), Date(i32::MAX))
    {
        if let Some(day) = CalendarColumns::new(&chunk).session_dates.last() {
            last = last.max(Date(*day));
        }
    }
    let day = last.next();
    let body = format!(r#"{{"data":[{{"Date":"{day}","HolDiv":"0"}}]}}"#);
    let mut ingest = plane.ingest().unwrap();
    ingest.add_calendar(body.as_bytes(), day, day).unwrap();
    ingest.publish().unwrap();
}

/// How many `daily_market` segment files the current view has, and the most rows of one.
fn daily_market_segments(root: &Path) -> Value {
    let dir = root.join("data-plane");
    let current = std::fs::read_to_string(dir.join("CURRENT")).unwrap();
    let manifest: Value = serde_json::from_slice(
        &std::fs::read(dir.join("views").join(format!("{}.json", current.trim()))).unwrap(),
    )
    .unwrap();
    let segments = manifest["relations"]["daily_market"].as_array().unwrap();
    json!({
        "count": segments.len(),
        "max_rows": segments.iter().filter_map(|s| s["rows"].as_u64()).max(),
        "first": segments.first().map(|s| format!("{}..{}", s["min_date"], s["max_date"])),
    })
}

/// Sums the child's `QRP_PROFILE phase=<name> ms=<ms> calls=<n>` lines by phase.
fn phases(stderr: &str) -> BTreeMap<String, Value> {
    let mut sums: BTreeMap<String, (f64, u64)> = BTreeMap::new();
    for line in stderr.lines() {
        let Some(fields) = line.strip_prefix("QRP_PROFILE ") else {
            continue;
        };
        let field = |name: &str| {
            fields
                .split(' ')
                .find_map(|part| part.strip_prefix(name)?.strip_prefix('='))
                .unwrap_or_else(|| panic!("no {name} in {line}"))
        };
        let sum = sums.entry(field("phase").to_owned()).or_default();
        sum.0 += field("ms").parse::<f64>().unwrap();
        sum.1 += field("calls").parse::<u64>().unwrap();
    }
    sums.into_iter()
        .map(|(phase, (ms, calls))| (phase, json!({"ms": ms, "calls": calls})))
        .collect()
}

/// Each Strategy case's time over its floor (`floor`), in all and per phase (the phases
/// with `QRP_PROFILE`), and whether the floor wrote the case's role and qualification files.
/// A case's phases are the profile's: `read` = `eval.read`, the price reads (`eval.node.Bar`),
/// the grid, history and resume; `population` = the universe and the candidate
/// qualification; `nodes` = `eval.lanes` without the price reads; `write` = the rest of
/// `preview.roles` (the role files and the links); `day_loop` = `preview.meta`,
/// `preview.day_loop` and `preview.finish`.
fn floor_ratios(cases: &serde_json::Map<String, Value>) -> Value {
    let Some(floor) = cases.get("floor") else {
        return Value::Null;
    };
    let mut out = serde_json::Map::new();
    for (case, shape) in [
        ("case_b", "case_b"),
        ("sweep", "sweep"),
        ("strategies", "strategies"),
        ("strategies_shared", "strategies"),
    ] {
        let (Some(measured), Some(bound)) = (cases.get(case), floor["detail"].get(shape)) else {
            continue;
        };
        let detail = &measured["detail"];
        let runs = detail["runs"].as_array().unwrap();
        // On several lanes the sets overlap: the sweep's wall time (its areas are hashed
        // after it).
        let total = match detail["wall_ms"].as_f64() {
            Some(wall) if detail.get("lanes").is_some() => wall,
            _ => {
                detail["shared_ms"].as_f64().unwrap_or(0.0)
                    + runs.iter().map(|r| r["ms"].as_f64().unwrap()).sum::<f64>()
            }
        };
        let same = runs
            .iter()
            .zip(bound["files"].as_array().unwrap())
            .all(|(run, files)| {
                files
                    .as_object()
                    .unwrap()
                    .iter()
                    .all(|(name, digest)| run["digest"][name] == *digest)
            });
        let mut ratio = json!({
            "ms": total,
            "floor_ms": bound["ms"],
            "ratio": total / bound["ms"].as_f64().unwrap(),
            "floor_same_files": same,
        });
        if let Some(phases) = measured.get("phases") {
            let ms = |names: &[&str]| -> f64 {
                names
                    .iter()
                    .filter_map(|n| phases.get(*n).and_then(|p| p["ms"].as_f64()))
                    .sum()
            };
            let read = ms(&[
                "eval.read",
                "eval.node.Bar",
                "eval.plan_grid",
                "eval.history",
                "eval.resume",
            ]);
            let population = ms(&["eval.qualification", "preview.qualification"]);
            let nodes = ms(&["eval.lanes"]) - ms(&["eval.node.Bar"]);
            let evaluated = ms(&[
                "eval.read",
                "eval.plan_grid",
                "eval.history",
                "eval.resume",
                "eval.qualification",
                "eval.cross",
                "eval.lanes",
                "preview.qualification",
            ]);
            let write = ms(&[
                "preview.roles",
                "preview.role.filter",
                "preview.role.entry",
                "preview.role.exit",
            ]) - evaluated;
            let day_loop = ms(&["preview.meta", "preview.day_loop", "preview.finish"]);
            let mut by_phase = serde_json::Map::new();
            for (phase, value) in [
                ("read", read),
                ("population", population),
                ("nodes", nodes),
                ("write", write),
                ("day_loop", day_loop),
            ] {
                let bound = bound[format!("{phase}_ms")].as_f64().unwrap();
                by_phase.insert(
                    phase.to_owned(),
                    json!({"ms": value, "floor_ms": bound, "ratio": value / bound}),
                );
            }
            ratio["phases"] = Value::Object(by_phase);
        }
        out.insert(case.to_owned(), ratio);
    }
    Value::Object(out)
}

fn main() {
    // A sealed Data Plane in `--root` (data.md §4.14) is read with the keys kept as files in
    // this directory: the `keys` of the home it was sealed in under `QRP_DATA_KEYS=file`.
    // The children inherit it.
    if let Some(keys) = std::env::var_os("QRP_BENCH_KEYS") {
        qrp_data::sealed::install(std::sync::Arc::new(qrp_data::sealed::FileKeys::new(
            Path::new(&keys),
        )));
    }
    let options = options();
    if let Some(case) = &options.child {
        child(case, options.root.as_deref().unwrap(), &options);
        return;
    }
    let temporary = tempfile::tempdir().unwrap();
    let root = options
        .root
        .clone()
        .unwrap_or_else(|| temporary.path().to_owned());
    let started = Instant::now();
    let reused = DataPlane::new(&root)
        .open_view()
        .is_ok_and(|view| view.instrument_ids().next().is_some());
    if !reused {
        eprintln!(
            "batch_bench: generating {} instruments x {} sessions in {}",
            options.instruments,
            options.sessions,
            root.display()
        );
        generate(
            &root,
            options.instruments,
            options.sessions,
            options.publish_every,
            options.market_cap,
        );
    }
    let generate_ms = started.elapsed().as_secs_f64() * 1e3;
    if reused {
        give_lineage(&root);
    }
    let relayout = options.relayout.then(|| {
        let started = Instant::now();
        let publication = DataPlane::new(&root).relayout().unwrap();
        json!({
            "published": matches!(publication, Publication::Published { .. }),
            "ms": started.elapsed().as_secs_f64() * 1e3,
        })
    });
    let view = DataPlane::new(&root).open_view().unwrap();
    let instruments = view.instrument_ids().count();
    drop(view);
    let sessions = sessions_of(&root).len();

    let mut cases = serde_json::Map::new();
    for case in &options.cases {
        eprintln!("batch_bench: {case}");
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--child", case, "--sets", &options.sets.to_string()])
            .args(["--window", &options.window.to_string()])
            .args(["--parallel", &options.parallel.to_string()])
            .args(["--live-every", &options.live_every.to_string()])
            .args(["--fx-years", &options.fx_years.to_string()])
            .args(
                options
                    .lanes
                    .iter()
                    .flat_map(|lanes| ["--lanes".to_owned(), lanes.to_string()]),
            )
            .arg("--root")
            .arg(&root)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "case {case} failed: {stdout}\n{stderr}"
        );
        let report = stdout
            .lines()
            .find_map(|line| line.strip_prefix("QRP_BENCH "))
            .unwrap_or_else(|| panic!("no report from case {case}: {stdout}"));
        let mut report: Value = serde_json::from_str(report).unwrap();
        let phases = phases(&stderr);
        if !phases.is_empty() {
            report["phases"] = json!(phases);
        }
        cases.insert(case.clone(), report);
    }
    // The sweep's sets under the live jobs are those of the sweep alone.
    let same = match (cases.get("sweep"), cases.get("live")) {
        (Some(sweep), Some(live)) => {
            let digests = |runs: &Value| -> Vec<Value> {
                runs.as_array()
                    .unwrap()
                    .iter()
                    .map(|r| json!([r["fills"], r["digest"]]))
                    .collect()
            };
            Some(digests(&sweep["detail"]["runs"]) == digests(&live["detail"]["sweep"]["runs"]))
        }
        _ => None,
    };
    let summary = json!({
        "live_sweep_same_as_sweep": same,
        "instruments": instruments,
        "sessions": sessions,
        "sets": options.sets,
        "generated": !reused,
        "generate_ms": generate_ms,
        "relayout": relayout,
        "daily_market_segments": daily_market_segments(&root),
        "profile": qrp_data::profile::enabled(),
        "over_floor": floor_ratios(&cases),
        "cases": cases,
    });
    println!("{}", serde_json::to_string_pretty(&summary).unwrap());
}
