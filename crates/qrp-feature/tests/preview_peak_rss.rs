//! Resource gate: Feature Preview over ~4,400 instruments × 250 sessions stays under the
//! per-process peak RSS limit. The child process (this test binary re-run with
//! `CHILD_ROOT` set) does what the screen does for one Feature: the Preview context
//! (instrument list, group keys, the first qualified instrument), an RSI-like Instrument
//! Preview with `wilder_mean`, a Market aggregation of the same RSI over every instrument,
//! and the selected day's detail. The measurement excludes generating and ingesting data.

use std::fmt::Write;
use std::process::Command;
use std::time::Instant;

use qrp_data::peak_rss::{PEAK_RSS_LIMIT_BYTES, peak_rss_bytes};
use qrp_data::{DataPlane, Date};
use qrp_feature::{PreviewRequest, Target, context, evidence, preview};

/// A Feature source checked with no saved Feature to call.
fn compile(
    source: &str,
    values: &[(String, qrp_dsl::ParamValue)],
) -> Result<qrp_dsl::Program, qrp_feature::PreviewError> {
    qrp_feature::compile(source, values, &qrp_dsl::expand::NoFeatures).map(|c| c.program)
}

const TEST_NAME: &str = "feature_preview_peak_rss_stays_under_limit";
const CHILD_ROOT: &str = "QRP_FEATURE_PREVIEW_CHILD_ROOT";
const INSTRUMENTS: usize = 4_400;
/// One warm-up session for `difference`, then the 250 previewed sessions.
const SESSIONS: usize = 251;

/// RSI(14) from Wilder means of gains and losses, starting on the first session.
const RSI: &str = "100 - 100 / (1 + wilder_mean(clip(difference(c.close), 0, 100000), $p, start=\"2024-01-02T00:00:00Z\")
  / wilder_mean(clip(-difference(c.close), 0, 100000), $p, start=\"2024-01-02T00:00:00Z\"))";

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
        let code = format!("{:04}0", 1000 + i);
        // A deterministic zig-zag so gains and losses both occur.
        let close = 100.0 + (i % 500) as f64 + ((k * 7 + i) % 13) as f64 * 0.5;
        write!(
            bars,
            r#"{{"Date":"{session}","Code":"{code}","O":{close},"H":{close},"L":{close},"C":{close},"Vo":{vo},"AdjFactor":1.0}}"#,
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

fn preview_everything(root: &str) {
    let view = DataPlane::new(root.as_ref()).open_view().unwrap();
    let ctx = context(&view);
    let instrument = ctx.default_instrument.clone().unwrap();
    let (from, to) = (ctx.sessions[1], ctx.sessions[SESSIONS - 1]);

    let rsi = compile(&format!("$p:14\ninput primary c: equity_bar\n{RSI}"), &[]).unwrap();
    let single = preview(
        &view,
        &rsi,
        &PreviewRequest {
            from,
            to,
            target: Target::Instrument(instrument),
        },
    )
    .unwrap();
    let known = single.points.iter().filter(|p| p.value.is_some()).count();

    let market = compile(
        &format!("$p:14\ninput primary c: equity_bar\nmean({RSI})"),
        &[],
    )
    .unwrap();
    let aggregate = preview(
        &view,
        &market,
        &PreviewRequest {
            from,
            to,
            target: Target::Market,
        },
    )
    .unwrap();
    let detail = evidence(&view, &market, &Target::Market, to).unwrap();
    let peak = peak_rss_bytes().unwrap();
    println!(
        "QRP_FEATURE_PREVIEW days={} known={known} market_days={} admitted={} members={} instruments={} peak_rss_bytes={peak}",
        single.points.len(),
        aggregate.points.len(),
        detail.admitted.unwrap_or(0),
        detail.members.len(),
        ctx.instruments.len(),
    );
}

#[test]
fn feature_preview_peak_rss_stays_under_limit() {
    if let Ok(root) = std::env::var(CHILD_ROOT) {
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

    let preview_started = Instant::now();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([TEST_NAME, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_ROOT, root.path())
        .output()
        .unwrap();
    let previewed = preview_started.elapsed();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "child failed: {stdout}\n{stderr}");
    let report = stdout
        .lines()
        .find_map(|line| {
            line.split_once("QRP_FEATURE_PREVIEW ")
                .map(|(_, report)| report)
        })
        .unwrap_or_else(|| panic!("no report in child output: {stdout}"));
    let field = |name: &str| -> u64 {
        report
            .split(' ')
            .find_map(|part| part.strip_prefix(&format!("{name}=")))
            .and_then(|value| value.parse().ok())
            .unwrap()
    };
    eprintln!(
        "feature preview: days={} known={} admitted={} members={} peak_rss_bytes={} ingest={ingested:?} preview={previewed:?}",
        field("days"),
        field("known"),
        field("admitted"),
        field("members"),
        field("peak_rss_bytes")
    );
    assert_eq!(field("days") as usize, SESSIONS - 1);
    assert_eq!(field("market_days") as usize, SESSIONS - 1);
    assert_eq!(field("instruments") as usize, INSTRUMENTS);
    // The RSI has values from the 14th change on.
    assert!(field("known") > 200);
    assert_eq!(field("members") as usize, INSTRUMENTS);
    assert_eq!(field("admitted") as usize, INSTRUMENTS);
    assert!(
        field("peak_rss_bytes") <= PEAK_RSS_LIMIT_BYTES,
        "peak RSS {} exceeds {PEAK_RSS_LIMIT_BYTES}",
        field("peak_rss_bytes")
    );
}
