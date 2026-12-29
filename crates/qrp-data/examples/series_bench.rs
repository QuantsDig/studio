//! Times a view's first reading of the series kept beside the Data Plane, from the files
//! and from the declared relations that hold the same rows (docs/spec/data.md §4.24), on
//! synthetic values of about the size of the real files:
//!
//! ```text
//! cargo run --release -p qrp-data --example series_bench
//! ```

use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use qrp_data::{COT_COLUMNS, COT_MARKETS, DataPlane, Date, RATE_CURRENCIES};

/// Days of reference rates (about 27 years of business days) of this many currencies.
const REFERENCE_DAYS: i32 = 7_000;
const REFERENCE_CURRENCIES: usize = 30;
/// Weeks of reports of every market (about 20 years).
const REPORT_WEEKS: i32 = 1_040;
/// Changes of a policy rate, per currency.
const RATE_CHANGES: i32 = 400;
const READS: usize = 15;

fn write(root: &Path) {
    let series = root.join("series");
    std::fs::create_dir_all(&series).unwrap();
    let start = Date::from_ymd(1999, 1, 4).unwrap().0;

    let mut text = String::from("date,currency,percent,known\n");
    for (c, (currency, _)) in RATE_CURRENCIES.iter().enumerate() {
        for i in 0..RATE_CHANGES {
            let date = Date(start + i * 23 + c as i32);
            let percent = f64::from((i * 7 + c as i32) % 40) / 8.0;
            writeln!(text, "{date},{currency},{percent},{}", date.next()).unwrap();
        }
    }
    std::fs::write(series.join("policy_rate.csv"), text).unwrap();

    let mut text = String::from("date,known");
    for c in 0..REFERENCE_CURRENCIES {
        let name: String = [b'A' + (c / 26) as u8, b'A' + (c % 26) as u8, b'X']
            .iter()
            .map(|byte| char::from(*byte))
            .collect();
        write!(text, ",{name}").unwrap();
    }
    text.push('\n');
    for i in 0..REFERENCE_DAYS {
        let date = Date(start + i);
        write!(text, "{date},{}", date.next()).unwrap();
        for c in 0..REFERENCE_CURRENCIES {
            write!(
                text,
                ",{}",
                1.0 + f64::from((i * 31 + c as i32 * 17) % 9_973) / 100.0
            )
            .unwrap();
        }
        text.push('\n');
    }
    std::fs::write(series.join("fx_ref_ecb.csv"), text).unwrap();

    let mut text = String::from("date,market,known");
    for (name, _) in COT_COLUMNS {
        write!(text, ",{name}").unwrap();
    }
    text.push('\n');
    let mut out = String::from("date,released,source\n");
    let first = Date::from_ymd(2006, 6, 13).unwrap().0;
    for w in 0..REPORT_WEEKS {
        let date = Date(first + w * 7);
        writeln!(out, "{date},{},observed", Date(date.0 + 3)).unwrap();
        for (m, (market, _)) in COT_MARKETS.iter().enumerate() {
            write!(text, "{date},{market},{}", Date(date.0 + 4)).unwrap();
            for c in 0..COT_COLUMNS.len() {
                write!(
                    text,
                    ",{}",
                    1_000 + (w * 13 + m as i32 * 101 + c as i32 * 7) % 90_000
                )
                .unwrap();
            }
            text.push('\n');
        }
    }
    std::fs::write(series.join("cot.csv"), text).unwrap();
    std::fs::write(series.join("cot_released.csv"), out).unwrap();
}

/// The median milliseconds of opening a view and reading each series for the first time,
/// and how many rows were read.
fn first_reads(plane: &DataPlane) -> ([f64; 3], usize) {
    let mut times: [Vec<f64>; 3] = Default::default();
    let mut rows = 0;
    for _ in 0..READS {
        let view = plane.open_view().unwrap();
        let at = Instant::now();
        let rates = view.policy_rates().unwrap();
        times[0].push(at.elapsed().as_secs_f64() * 1e3);
        let at = Instant::now();
        let reference = view.fx_reference().unwrap();
        times[1].push(at.elapsed().as_secs_f64() * 1e3);
        let at = Instant::now();
        let cot = view.cot().unwrap();
        times[2].push(at.elapsed().as_secs_f64() * 1e3);
        rows = RATE_CURRENCIES
            .iter()
            .map(|(currency, _)| rates.rows(currency).len())
            .sum::<usize>()
            + reference.rows().len()
            + cot.rows().len();
    }
    let median = |times: &mut Vec<f64>| {
        times.sort_by(f64::total_cmp);
        times[times.len() / 2]
    };
    let [a, b, c] = &mut times;
    ([median(a), median(b), median(c)], rows)
}

fn main() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root);
    let plane = DataPlane::new(root);
    let (files, rows) = first_reads(&plane);
    println!("rows read: {rows}");
    println!(
        "from the files:     policy rates {:.2} ms, reference rates {:.2} ms, reports {:.2} ms",
        files[0], files[1], files[2]
    );
    let at = Instant::now();
    let synced = qrp_data::sync_series(&plane, root, 1, false).unwrap();
    println!(
        "sync (first): {:.0} ms, {} rows added",
        at.elapsed().as_secs_f64() * 1e3,
        synced.iter().map(|series| series.added).sum::<usize>()
    );
    assert!(synced.iter().all(|series| series.read));
    let at = Instant::now();
    qrp_data::sync_series(&plane, root, 2, false).unwrap();
    println!(
        "sync (nothing new): {:.0} ms",
        at.elapsed().as_secs_f64() * 1e3
    );
    let view = plane.open_view().unwrap();
    assert_eq!(qrp_data::series_read_from_relations(&view, root).len(), 4);
    let (relations, again) = first_reads(&plane);
    assert_eq!(rows, again);
    println!(
        "from the relations: policy rates {:.2} ms, reference rates {:.2} ms, reports {:.2} ms",
        relations[0], relations[1], relations[2]
    );
    println!(
        "peak RSS: {} MB",
        qrp_data::peak_rss::peak_rss_bytes().expect("peak RSS") / (1 << 20)
    );
}
