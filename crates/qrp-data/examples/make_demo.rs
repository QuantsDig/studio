//! Writes the synthetic data a distribution carries or a picture is taken on, in the current
//! format of the Data Plane (runtime.md §1.6, §1.6.1):
//! `cargo run --release -p qrp-data --example make_demo -- <dist>/demo` for the demo,
//! `… -- --showcase <data root> [<last day>[T<HH:MM>]]` for the showcase (a data root of its
//! own, never a real one). The last day is 2026-10-30 unless given (`YYYY-MM-DD`); the
//! 1-minute bars end at `HH:MM` in Japan of the day after it when given (the time a picture
//! is taken), else at 06:00 of that day. `… -- --world <n1,n2,n3> <data root>` writes the
//! synthetic world of three markets (`qrp_data::synthetic_world`, 旧Issue 2215): `n1` instruments
//! of 合成プライム (`Mkt` 0111), `n2` of 合成スタンダード, `n3` of 合成グロース, as a data root of
//! its own (`write` puts the mark of a showcase in it).

use std::path::Path;

use qrp_data::Date;
use qrp_data::showcase::{TO, evening_of, write_until};

/// The last day and the end of the 1-minute bars (UTC seconds) of `text`.
fn until(text: &str) -> (Date, i64) {
    let (day, time) = match text.split_once('T') {
        Some((day, time)) => (day, Some(time)),
        None => (text, None),
    };
    let day = Date::parse(day).expect("the last day as YYYY-MM-DD");
    let end = match time {
        None => evening_of(day),
        Some(time) => {
            let (hour, minute) = time.split_once(':').expect("the time as HH:MM");
            let (hour, minute): (i64, i64) = (
                hour.parse().expect("the hour"),
                minute.parse().expect("the minute"),
            );
            assert!(
                (0..24).contains(&hour) && (0..60).contains(&minute),
                "a time of the day"
            );
            // HH:MM in Japan of the day after the last one.
            (day.0 as i64 + 1) * 86_400 + hour * 3600 + minute * 60 - 9 * 3600
        }
    };
    (day, end)
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, counts, dest] = arguments.as_slice()
        && flag == "--world"
    {
        let counts: Vec<usize> = counts
            .split(',')
            .map(|n| n.parse().expect("a count of instruments"))
            .collect();
        let [n1, n2, n3] = counts[..] else {
            panic!("--world takes three counts: <n1,n2,n3>");
        };
        let dest = Path::new(dest);
        assert!(!dest.exists(), "{} already exists", dest.display());
        std::fs::create_dir_all(dest).expect("create the directory");
        let made =
            qrp_data::synthetic_world::write(dest, [n1, n2, n3]).expect("the synthetic world");
        println!("{made:?}");
        return;
    }
    let (showcase, dest, to) = match arguments.as_slice() {
        [flag, dest] if flag == "--showcase" => (true, dest, TO),
        [flag, dest, to] if flag == "--showcase" => (true, dest, to.as_str()),
        [dest] if !dest.starts_with("--") => (false, dest, ""),
        _ => panic!(
            "usage: make_demo <directory> | make_demo --showcase <directory> [<last day>[T<HH:MM>]]"
        ),
    };
    let dest = Path::new(dest);
    assert!(!dest.exists(), "{} already exists", dest.display());
    std::fs::create_dir_all(dest).expect("create the directory");
    let made = if showcase {
        let (day, end) = until(to);
        write_until(dest, day, end)
    } else {
        qrp_data::synthetic::write(dest)
    };
    println!("{:?}", made.expect("the synthetic data"));
}
