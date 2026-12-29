//! Resource gate: a Strategy Preview with an RSI-like Entry (`wilder_mean` relative
//! strength, ranked per day) over ~4,400 instruments × 250 sessions stays under the
//! per-process peak RSS limit. The Preview runs in a child process (this test binary re-run
//! with `CHILD_ROOT` set) so that the measurement excludes generating and ingesting the
//! data. It also covers the DSL evaluation of the same expression over every instrument,
//! and what the Strategy screen reads afterwards through the API: a page of each detail
//! table (including the last page of decisions) and one instrument's view.

use std::fmt::Write;
use std::process::Command;
use std::time::Instant;

use qrp_data::peak_rss::{PEAK_RSS_LIMIT_BYTES, peak_rss_bytes};
use qrp_data::{DataPlane, Date};
use qrp_dsl::{ParamValue, Settings};
use qrp_engine::{Costs, Decimal};
use qrp_strategy::{
    Definition, Filter, PAGE_ROWS, PreviewArea, PreviewRequest, Threshold, instrument_prices,
    preview,
};

const TEST_NAME: &str = "rsi_like_preview_peak_rss_stays_under_limit";
const CHILD_ROOT: &str = "QRP_PREVIEW_CHILD_ROOT";
/// Set in the second child: the same Preview with a dynamic `universe(…)` of the two stages.
const CHILD_UNIVERSE: &str = "QRP_PREVIEW_CHILD_UNIVERSE";
/// Set in the third child: a grid of sets (`$p` 8 to 15) run together in a job whose lanes are
/// all free, so that the sets' day loops run at once.
const CHILD_GRID: &str = "QRP_PREVIEW_CHILD_GRID";
/// Set in the children that read the Data Plane sealed (docs/spec/data.md §4.14): where its
/// key is kept.
const CHILD_KEYS: &str = "QRP_PREVIEW_CHILD_KEYS";
const UNIVERSE: &str = "
universe c.volume > 1500
universe top_n(c.close, 1500)";
const INSTRUMENTS: usize = 4_400;
/// One warm-up session for `pct_change`, then the 250 previewed sessions.
const SESSIONS: usize = 251;

const DECLARATIONS: &str = "$p:14
import primary jquants.equity.daily as c";

/// Relative strength from Wilder means of gains and of absolute changes, ranked per day.
const ENTRY: &str =
    "rank(wilder_mean(clip(pct_change(c.adj_close), 0, 1000), $p, start=\"2024-01-02T00:00:00Z\")
  / wilder_mean(abs(pct_change(c.adj_close)), $p, start=\"2024-01-02T00:00:00Z\"))";

const EXIT: &str = "pct_change(c.close) < 0";

fn calendar() -> Vec<(Date, bool)> {
    let mut day = Date::parse("2024-01-01").unwrap();
    let mut days = Vec::new();
    let mut sessions = 0;
    while sessions < SESSIONS {
        // 1970-01-01 was a Thursday; (days + 3) % 7 is 0 on Mondays.
        let session = (day.0 + 3).rem_euclid(7) < 5;
        sessions += usize::from(session);
        days.push((day, session));
        day = day.next();
    }
    days
}

fn code(i: usize) -> String {
    format!("{:04}0", 1000 + i)
}

fn bodies(k: usize, session: Date) -> (String, String) {
    let mut bars = String::with_capacity(INSTRUMENTS * 120);
    let mut master = String::with_capacity(INSTRUMENTS * 120);
    bars.push_str(r#"{"data":["#);
    master.push_str(r#"{"data":["#);
    for i in 0..INSTRUMENTS {
        if i > 0 {
            bars.push(',');
            master.push(',');
        }
        let code = code(i);
        // A deterministic zig-zag so gains and losses both occur.
        let close = 100.0 + (i % 500) as f64 + ((k * 7 + i) % 13) as f64 * 0.5;
        let factor = if (i * 31 + k).is_multiple_of(997) {
            "0.5"
        } else {
            "1.0"
        };
        // Every row is priced: one NULL close would leave that instrument's prefix
        // incomplete forever and so every day's rank incomplete (tested in qrp-dsl tests/eval.rs).
        write!(
            bars,
            r#"{{"Date":"{session}","Code":"{code}","O":{close},"H":{close},"L":{close},"C":{close},"Vo":{vo},"AdjFactor":{factor}}}"#,
            vo = 1000 + i,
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

/// The grid: eight sets over the period with one window each (its records are the values
/// alone, as a QQL query's), in a job of a scheduler with every room free.
fn grid_everything(root: &str) {
    use qrp_data::schedule::{Priority, Scheduler, Weight};
    use qrp_strategy::{PreviewWindow, WindowRecords, WindowSet, preview_window_sets};
    use std::sync::OnceLock;

    let view = DataPlane::new(root.as_ref()).open_view().unwrap();
    let sessions: Vec<Date> = calendar()
        .into_iter()
        .filter(|d| d.1)
        .map(|d| d.0)
        .collect();
    let definition = Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: DECLARATIONS.to_owned(),
        filter: None,
        entry: ENTRY.to_owned(),
        exit: EXIT.to_owned(),
        exit1: None,
        entry_threshold: Threshold::Value(0.9),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    };
    let request = PreviewRequest {
        holding: Default::default(),
        from: sessions[1],
        to: sessions[SESSIONS - 1],
        initial_cash: Decimal::from(10_000_000),
        costs: Costs {
            commission_rate: 0.001,
            slippage_bps: 5.0,
            withholding_tax: false,
        },
        settings: Settings {
            target_gross_budget_jpy: 10_000_000,
            minimum_purchasable_lots: 1,
        },
        sizing: qrp_strategy::providers::TACHIBANA,
        provider: qrp_strategy::providers::Provider::Rate,
        record_volume: false,
    };
    let bindings: Vec<Vec<(&str, ParamValue)>> =
        (8..16).map(|p| vec![("p", ParamValue::Int(p))]).collect();
    let base = std::path::Path::new(root);
    let roles: Vec<_> = (0..bindings.len())
        .map(|k| base.join(format!("grid-roles-{k}")))
        .collect();
    let windows_area: Vec<_> = (0..bindings.len())
        .map(|k| base.join(format!("grid-window-{k}")))
        .collect();
    let values: Vec<OnceLock<_>> = bindings.iter().map(|_| OnceLock::new()).collect();
    let windows: Vec<[PreviewWindow<'_>; 1]> = (0..bindings.len())
        .map(|k| {
            [PreviewWindow {
                from: request.from,
                to: request.to,
                initial_cash: request.initial_cash,
                settings: request.settings,
                allocation: None,
                area: &windows_area[k],
                records: WindowRecords::Values(&values[k]),
            }]
        })
        .collect();
    let sets: Vec<WindowSet<'_>> = (0..bindings.len())
        .map(|k| WindowSet {
            definition: &definition,
            parameters: &bindings[k],
            area: &roles[k],
            windows: &windows[k],
        })
        .collect();
    let started = Instant::now();
    let results = Scheduler::new(7)
        .submit(Priority::Interactive, Weight::Heavy)
        .run(|_| {
            // `serial`: the day loops one set after another, to compare with.
            if std::env::var(CHILD_GRID).is_ok_and(|v| v == "serial") {
                qrp_strategy::with_set_loop_bytes(0, || {
                    preview_window_sets(&view, &sets, &request).unwrap()
                })
            } else {
                preview_window_sets(&view, &sets, &request).unwrap()
            }
        })
        .unwrap();
    let grid_ms = started.elapsed().as_millis();
    let fills: u64 = results
        .iter()
        .map(|windows| windows[0].as_ref().unwrap().counts.fills)
        .sum();
    let peak = peak_rss_bytes().unwrap();
    println!(
        "QRP_PREVIEW days={} fills={fills} orders=0 peak_rss_bytes={peak} preview_ms={grid_ms}",
        SESSIONS - 1
    );
}

fn preview_everything(root: &str) {
    if std::env::var(CHILD_GRID).is_ok() {
        grid_everything(root);
        return;
    }
    let view = DataPlane::new(root.as_ref()).open_view().unwrap();
    let sessions: Vec<Date> = calendar()
        .into_iter()
        .filter(|d| d.1)
        .map(|d| d.0)
        .collect();
    let definition = Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: if std::env::var(CHILD_UNIVERSE).is_ok() {
            format!("{DECLARATIONS}{UNIVERSE}")
        } else {
            DECLARATIONS.to_owned()
        },
        filter: None,
        entry: ENTRY.to_owned(),
        exit: EXIT.to_owned(),
        exit1: None,
        entry_threshold: Threshold::Value(0.9),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    };
    let request = PreviewRequest {
        holding: Default::default(),
        from: sessions[1],
        to: sessions[SESSIONS - 1],
        initial_cash: Decimal::from(10_000_000),
        costs: Costs {
            commission_rate: 0.001,
            slippage_bps: 5.0,
            withholding_tax: false,
        },
        settings: Settings {
            target_gross_budget_jpy: 10_000_000,
            minimum_purchasable_lots: 1,
        },
        sizing: qrp_strategy::providers::TACHIBANA,
        provider: qrp_strategy::providers::Provider::Rate,
        record_volume: false,
    };
    let area = std::path::Path::new(root).join("preview");
    let mut days = 0usize;
    let started = Instant::now();
    let summary = preview(
        &view,
        &definition,
        &[("p", ParamValue::Int(14))],
        &request,
        &area,
        |_| {
            days += 1;
            std::ops::ControlFlow::Continue(())
        },
    )
    .unwrap();
    let preview_ms = started.elapsed().as_millis();
    // What the screen reads afterwards (the API's detail tables and instrument view):
    // a page of every table, the last page of decisions, and one instrument's view.
    let read = PreviewArea::open(&area).unwrap();
    let all = Filter::default();
    let decisions = read.decisions_page(&all, 0).unwrap();
    let last_page = decisions.total.div_ceil(PAGE_ROWS) - 1;
    assert_eq!(
        read.decisions_page(&all, last_page).unwrap().rows.len(),
        decisions.total - last_page * PAGE_ROWS
    );
    read.trades_page(&all, 0).unwrap();
    read.orders_page(&all, 0).unwrap();
    read.contributions_page(&all, 0).unwrap();
    read.instruments_page(&all, 0).unwrap();
    read.holdings_page(&all, 0).unwrap();
    let id = read.trades_page(&all, 0).unwrap().rows[0]
        .instrument_id
        .clone();
    let (mine, _) = read.instrument_decisions(&id).unwrap();
    assert_eq!(mine.len(), SESSIONS - 1);
    read.instrument_fills(&id).unwrap();
    instrument_prices(&view, &id, request.from, request.to);
    let peak = peak_rss_bytes().unwrap();
    let orders = read.orders().unwrap().len();
    println!(
        "QRP_PREVIEW days={days} fills={} orders={orders} peak_rss_bytes={peak} preview_ms={preview_ms} final_equity={}",
        summary.counts.fills, summary.result.final_equity
    );
}

#[test]
fn rsi_like_preview_peak_rss_stays_under_limit() {
    if let Ok(root) = std::env::var(CHILD_ROOT) {
        if let Ok(keys) = std::env::var(CHILD_KEYS) {
            qrp_data::sealed::install(std::sync::Arc::new(qrp_data::sealed::FileKeys::new(
                keys.as_ref(),
            )));
        }
        preview_everything(&root);
        return;
    }
    let started = Instant::now();
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let days = calendar();
    let mut ingest = plane.ingest().unwrap();
    let calendar_body = format!(
        r#"{{"data":[{}]}}"#,
        days.iter()
            .map(|(d, session)| format!(r#"{{"Date":"{d}","HolDiv":"{}"}}"#, u8::from(*session)))
            .collect::<Vec<_>>()
            .join(",")
    );
    ingest
        .add_calendar(calendar_body.as_bytes(), days[0].0, days[days.len() - 1].0)
        .unwrap();
    for (k, (session, _)) in days.iter().filter(|d| d.1).enumerate() {
        let (bars, master) = bodies(k, *session);
        ingest.add_daily_bars(bars.as_bytes()).unwrap();
        ingest.add_master(master.as_bytes()).unwrap();
    }
    ingest.publish().unwrap();
    let ingested = started.elapsed();

    // The same Preview without and with a dynamic universe, each in a process of its own.
    let keys = tempfile::tempdir().unwrap();
    let child =
        |universe: bool, grid: Option<&str>, sealed: bool| -> (std::time::Duration, String) {
            let started = Instant::now();
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args([TEST_NAME, "--exact", "--nocapture", "--test-threads=1"])
                .env(CHILD_ROOT, root.path());
            if universe {
                command.env(CHILD_UNIVERSE, "1");
            }
            if let Some(mode) = grid {
                command.env(CHILD_GRID, mode);
            }
            if sealed {
                command.env(CHILD_KEYS, keys.path());
            }
            let output = command.output().unwrap();
            let took = started.elapsed();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "child failed: {stdout}\n{stderr}");
            let report = stdout
                .lines()
                .find_map(|line| line.split_once("QRP_PREVIEW ").map(|(_, report)| report))
                .unwrap_or_else(|| panic!("no report in child output: {stdout}"));
            (took, report.to_owned())
        };
    let field = |report: &str, name: &str| -> u64 {
        report
            .split(' ')
            .find_map(|part| part.strip_prefix(&format!("{name}=")))
            .and_then(|value| value.parse().ok())
            .unwrap()
    };
    let cases = [
        ("rsi-like preview", false, None),
        ("with a universe", true, None),
        ("grid of 8 sets, one at a time", false, Some("serial")),
        ("grid of 8 sets", false, Some("parallel")),
    ];
    let mut plain = Vec::new();
    // The same Previews of the plain Data Plane, then of it sealed: the same results.
    for sealed in [false, true] {
        if sealed {
            qrp_data::sealed::install(std::sync::Arc::new(qrp_data::sealed::FileKeys::new(
                keys.path(),
            )));
            plane.seal(true).unwrap();
        }
        for (k, (label, universe, grid)) in cases.into_iter().enumerate() {
            let label = if sealed {
                format!("{label}, sealed")
            } else {
                label.to_owned()
            };
            let (previewed, report) = child(universe, grid, sealed);

            eprintln!(
                "{label}: days={} fills={} orders={} peak_rss_bytes={} preview_ms={} ingest={ingested:?} child={previewed:?}",
                field(&report, "days"),
                field(&report, "fills"),
                field(&report, "orders"),
                field(&report, "peak_rss_bytes"),
                field(&report, "preview_ms")
            );
            assert_eq!(field(&report, "days") as usize, SESSIONS - 1);
            assert!(field(&report, "fills") > 0);
            assert!(
                field(&report, "peak_rss_bytes") <= PEAK_RSS_LIMIT_BYTES,
                "{label}: peak RSS {} exceeds {PEAK_RSS_LIMIT_BYTES}",
                field(&report, "peak_rss_bytes")
            );
            let outcome = (field(&report, "fills"), field(&report, "orders"));
            if sealed {
                assert_eq!(outcome, plain[k], "{label}");
            } else {
                plain.push(outcome);
            }
        }
    }
}
