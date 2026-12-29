//! Resource gate: the read path over ~4,400 instruments × 250 sessions stays under the
//! per-process peak RSS limit. The read runs in a child process (this test binary re-run with
//! `CHILD_ROOT` set) so that the measurement excludes generating and ingesting the data.

use std::fmt::Write;
use std::process::Command;
use std::time::Instant;

use qrp_data::peak_rss::{PEAK_RSS_LIMIT_BYTES, peak_rss_bytes};
use qrp_data::{BarColumns, CumulativeFactors, DataPlane, Date, Publication};

const TEST_NAME: &str = "read_path_peak_rss_stays_under_limit";
const CHILD_ROOT: &str = "QRP_READ_PATH_CHILD_ROOT";
const INSTRUMENTS: usize = 4_400;
const SESSIONS: usize = 250;
/// Sessions published one view per day after the initial bulk publish.
const DAILY_PUBLISHES: usize = 10;

fn sessions() -> Vec<Date> {
    let mut day = Date::parse("2024-01-01").unwrap();
    let mut sessions = Vec::with_capacity(SESSIONS);
    while sessions.len() < SESSIONS {
        // 1970-01-01 was a Thursday; (days + 3) % 7 is 0 on Mondays.
        if (day.0 + 3).rem_euclid(7) < 5 {
            sessions.push(day);
        }
        day = day.next();
    }
    sessions
}

/// One `equities/bars/daily` body for `session`; returns it with its number of priced rows.
fn daily_body(k: usize, session: Date) -> (String, usize) {
    let mut body = String::with_capacity(INSTRUMENTS * 160);
    body.push_str(r#"{"data":["#);
    let mut priced = 0;
    for i in 0..INSTRUMENTS {
        if i > 0 {
            body.push(',');
        }
        let code = format!("{:04}0", 1000 + i);
        let factor = if (i * 31 + k).is_multiple_of(997) {
            "0.5"
        } else if (i + 7 * k).is_multiple_of(1999) {
            "null"
        } else {
            "1.0"
        };
        if (i + k).is_multiple_of(211) {
            write!(
                body,
                r#"{{"Date":"{session}","Code":"{code}","O":null,"H":null,"L":null,"C":null,"Vo":null,"AdjFactor":{factor}}}"#
            )
            .unwrap();
        } else {
            priced += 1;
            let close = 100.0 + (i % 500) as f64 + k as f64 * 0.25;
            write!(
                body,
                r#"{{"Date":"{session}","Code":"{code}","O":{o},"H":{h},"L":{l},"C":{close},"UL":"0","LL":"0","Vo":{vo},"Va":1.0,"AdjFactor":{factor},"AdjC":{close}}}"#,
                o = close - 1.0,
                h = close + 2.0,
                l = close - 2.0,
                vo = 1000 + i,
            )
            .unwrap();
        }
    }
    body.push_str("]}");
    (body, priced)
}

fn read_everything(root: &str) {
    let view = DataPlane::new(root.as_ref()).open_view().unwrap();
    let sessions = sessions();
    let (first, last) = (sessions[0], sessions[SESSIONS - 1]);
    let ids: Vec<&str> = view.instrument_ids().collect();
    let market = view.daily_market(&ids, first, last);
    let factors = view.daily_adjustment(&ids, Date(i32::MIN), last);
    let mut rows = 0usize;
    let mut checksum = 0.0f64;
    for i in 0..market.len() {
        let cumulative = CumulativeFactors::new(market.chunks(i), factors.chunks(i));
        let mut row = 0;
        for chunk in market.chunks(i) {
            let bars = BarColumns::new(&chunk);
            for i in 0..chunk.len() {
                checksum += cumulative.adjust_price(row, bars.close[i])
                    + bars.open[i]
                    + bars.high[i]
                    + bars.low[i];
                row += 1;
            }
        }
        rows += row;
    }
    let peak = peak_rss_bytes().unwrap();
    println!("QRP_READ_PATH rows={rows} peak_rss_bytes={peak} checksum={checksum}");
}

#[test]
fn read_path_peak_rss_stays_under_limit() {
    if let Ok(root) = std::env::var(CHILD_ROOT) {
        read_everything(&root);
        return;
    }
    let started = Instant::now();
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let sessions = sessions();
    let mut priced = 0;
    let bulk = SESSIONS - DAILY_PUBLISHES;
    let mut ingest = plane.ingest().unwrap();
    for (k, session) in sessions[..bulk].iter().enumerate() {
        let (body, rows) = daily_body(k, *session);
        priced += rows;
        ingest.add_daily_bars(body.as_bytes()).unwrap();
    }
    assert!(matches!(
        ingest.publish().unwrap(),
        Publication::Published { .. }
    ));
    for (k, session) in sessions.iter().enumerate().skip(bulk) {
        let (body, rows) = daily_body(k, *session);
        priced += rows;
        let mut ingest = plane.ingest().unwrap();
        ingest.add_daily_bars(body.as_bytes()).unwrap();
        ingest.publish().unwrap();
    }
    let ingested = started.elapsed();

    let read_started = Instant::now();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([TEST_NAME, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_ROOT, root.path())
        .output()
        .unwrap();
    let read = read_started.elapsed();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "child failed: {stdout}");
    let report = stdout
        .lines()
        .find_map(|line| line.split_once("QRP_READ_PATH ").map(|(_, report)| report))
        .unwrap_or_else(|| panic!("no report in child output: {stdout}"));
    let field = |name: &str| -> u64 {
        report
            .split(' ')
            .find_map(|part| part.strip_prefix(&format!("{name}=")))
            .and_then(|value| value.parse().ok())
            .unwrap()
    };
    eprintln!(
        "read path: rows={} peak_rss_bytes={} ingest={ingested:?} read={read:?}",
        field("rows"),
        field("peak_rss_bytes")
    );
    assert_eq!(field("rows") as usize, priced);
    assert!(
        field("peak_rss_bytes") <= PEAK_RSS_LIMIT_BYTES,
        "peak RSS {} exceeds {PEAK_RSS_LIMIT_BYTES}",
        field("peak_rss_bytes")
    );
}
