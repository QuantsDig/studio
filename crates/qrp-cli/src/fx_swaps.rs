//! `quantsdig fetch-fx-swaps`: reads the swaps of GMOコイン's 外国為替FX from the JSON behind
//! its public swap calendar page, day by day, and adds them to `series/fx_swap.csv` of the
//! data root (docs/spec/data.md §4.18, [`qrp_data::FxSwaps`]).
//!
//! The JSON is not a documented API (GMO's FX API has no swaps, 2026-12-06): a day that is
//! not answered as expected is skipped and counted, never a failure of the run, and no
//! number of GMO is written anywhere but the file (not to the output, not to a log).

use std::io::Write;
use std::time::Duration;

use qrp_data::{Date, FxSwaps, SwapTold};

use crate::clock;
use crate::error::{Context, Error, Result};
use crate::home::Home;

pub const ARG: &str = "fetch-fx-swaps";
pub const DESCRIPTION: &str = "Read the swaps GMOコイン's 外国為替FX tells for each day from <from> to <to> (JST days; by default today and the 3 days after, whose amounts GMO tells ahead as planned) and add them to <data root>/series/fx_swap.csv (docs/spec/data.md §4.18): yen per 10,000 units for sell and buy, and the days counted, for its 21 pairs. The source is the JSON behind GMO's public swap calendar page, not a documented API: one request per day, at most one a second; a day that is not answered as expected is skipped and counted, and the run does not fail for it. Rows are only added: a row is kept with the first day it may be read (`known`), the day after the fetch (UTC); a planned amount that changes later is a new row, so a reading of a past day never changes. With `--history` (the first fetch of the past days, which GMO keeps from 2023) each row is known from the day before its own date (the day GMO tells a day's planned amount at the latest), and only the days the file has nothing to read for by then are filled. The Data Plane is not touched; deleting the file removes the swaps. The numbers are for the user's own research only: not shown, shared or published.";

/// The page's JSON: `?date=YYYYMMDD` answers that day's swaps of every pair.
const SOURCE: &str = "https://coin.z.com/api/v1/fx/master/getAllSwapListByDate";
/// The days after today a run without `--from`/`--to` reads.
const AHEAD_DAYS: i32 = 3;
/// The longest range one run reads (about the years GMO keeps, and then some).
const MOST_DAYS: i32 = 3 * 366 + 365;
/// The wait between two requests.
const BETWEEN: Duration = Duration::from_secs(1);
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BODY: u64 = 1 << 20;
const USER_AGENT: &str = "quantsdig";

/// What a run read, day by day.
#[derive(Debug, Default, PartialEq)]
pub struct Fetched {
    /// The swaps of the days answered.
    pub told: Vec<SwapTold>,
    /// The days answered with swaps.
    pub days: usize,
    /// The days answered without any (before GMO's first day, after its last planned one).
    pub empty: usize,
    /// The days skipped, with why (a code: `CONNECT`, `HTTP_<n>`, `BODY`, `NOT_JSON`,
    /// `STATUS`, `NO_DATA`, `ENTRY`).
    pub skipped: Vec<(Date, String)>,
    /// The entries of a product GMO did not have on 2026-12-06 (not kept).
    pub unknown_products: usize,
}

/// Reads every day from `from` to `to` with `get` (the answer's body, or why there was
/// none), waiting `wait` between two days.
pub fn fetch_days(
    from: Date,
    to: Date,
    mut get: impl FnMut(Date) -> std::result::Result<Vec<u8>, String>,
    mut wait: impl FnMut(),
) -> Fetched {
    let mut fetched = Fetched::default();
    let mut day = from;
    while day <= to {
        if day != from {
            wait();
        }
        match get(day).and_then(|body| qrp_data::gmo_swap_answer(&body).map_err(str::to_owned)) {
            Ok(read) => {
                fetched.unknown_products += read.unknown_products;
                if read.told.is_empty() {
                    fetched.empty += 1;
                } else {
                    fetched.days += 1;
                    fetched.told.extend(read.told);
                }
            }
            Err(code) => fetched.skipped.push((day, code)),
        }
        day = day.next();
    }
    fetched
}

/// `fetch-fx-swaps [--from <YYYY-MM-DD>] [--to <YYYY-MM-DD>] [--history]`.
pub fn run(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let usage = || {
        Error::Op(format!(
            "usage: quantsdig {ARG} [--from <YYYY-MM-DD>] [--to <YYYY-MM-DD>] [--history]"
        ))
    };
    let (mut from, mut to, mut history) = (None, None, false);
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        match *flag {
            "--history" => history = true,
            "--from" | "--to" => {
                let day = it
                    .next()
                    .and_then(|value| Date::parse(value))
                    .ok_or_else(usage)?;
                if *flag == "--from" {
                    from = Some(day);
                } else {
                    to = Some(day);
                }
            }
            _ => return Err(usage()),
        }
    }
    let now = clock::now_secs();
    let today = clock::jst_day_hour(now).0;
    let from = from.unwrap_or(today);
    let to = to.unwrap_or(Date(from.0.max(today.0) + AHEAD_DAYS));
    if to < from || to.0 - from.0 >= MOST_DAYS {
        return Err(Error::Op(format!(
            "{ARG}: --from {from} --to {to} is not a range of 1 to {MOST_DAYS} days"
        )));
    }
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let path = FxSwaps::path(&data_root);
    // Read before fetching: a file that cannot be read stops the run before any request.
    let mut swaps = FxSwaps::open(&data_root).context(|| format!("read {}", path.display()))?;
    let config = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent(USER_AGENT)
        .timeout_global(Some(TIMEOUT))
        .build();
    let http = ureq::Agent::new_with_config(config);
    let get = |day: Date| {
        let (year, month, dom) = day.ymd();
        let mut response = http
            .get(format!("{SOURCE}?date={year:04}{month:02}{dom:02}"))
            .call()
            .map_err(|_| "CONNECT".to_owned())?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(format!("HTTP_{status}"));
        }
        response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .map_err(|_| "BODY".to_owned())
    };
    let fetched = fetch_days(from, to, get, || std::thread::sleep(BETWEEN));
    // Known from the day after the fetch (UTC); the past days' first fetch, from the day
    // before each date.
    let known = (!history).then(|| Date((now.div_euclid(86_400)) as i32).next());
    let added = swaps.add(&fetched.told, known);
    if !added.added.is_empty() {
        swaps
            .write(&data_root)
            .context(|| format!("write {}", path.display()))?;
    }
    say(
        out,
        &format!(
            "fx swaps {from}..{to}: {} days read, {} days without swaps, {} days skipped; {} rows added, {} already told ({})",
            fetched.days,
            fetched.empty,
            fetched.skipped.len(),
            added.added.values().sum::<usize>(),
            added.already,
            path.display()
        ),
    )?;
    for (day, code) in &fetched.skipped {
        say(out, &format!("  skipped {day}: {code}"))?;
    }
    if fetched.unknown_products > 0 {
        say(
            out,
            &format!(
                "  {} entries of a product not in the table were left (GMO may have added a pair)",
                fetched.unknown_products
            ),
        )?;
    }
    for (pair, first, last) in swaps.span() {
        say(
            out,
            &format!(
                "  {pair}: {} rows added, {} rows kept, {first} to {last}",
                added.added.get(pair).copied().unwrap_or(0),
                swaps.rows(pair).len()
            ),
        )?;
    }
    Ok(())
}

fn say(out: &mut dyn Write, line: &str) -> Result<()> {
    writeln!(out, "{line}").context(|| "write the output".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every number here is made up; none is GMO's.

    fn day(text: &str) -> Date {
        Date::parse(text).expect("a date")
    }

    fn answer(date: &str, sell: &str) -> Vec<u8> {
        format!(
            r#"{{"status":0,"data":[{{"productId":100001,"swapDate":{date},"swapSell":"{sell}","swapBuy":"1","swapDays":1}}]}}"#
        )
        .into_bytes()
    }

    #[test]
    fn every_day_is_read_once_with_a_wait_between_and_a_bad_day_is_skipped() {
        let mut asked = Vec::new();
        let mut waits = 0;
        let fetched = fetch_days(
            day("2030-01-06"),
            day("2030-01-10"),
            |at| {
                asked.push(at);
                match at.0 - day("2030-01-06").0 {
                    0 => Ok(answer("20300106", "-1")),
                    1 => Err("HTTP_503".into()),
                    2 => Ok(b"<html>".to_vec()),
                    3 => Ok(br#"{"status":0,"data":[]}"#.to_vec()),
                    _ => Ok(answer("20300110", "-2")),
                }
            },
            || waits += 1,
        );
        assert_eq!(asked.len(), 5);
        assert_eq!(waits, 4);
        assert_eq!((fetched.days, fetched.empty), (2, 1));
        assert_eq!(
            fetched.skipped,
            vec![
                (day("2030-01-07"), "HTTP_503".to_owned()),
                (day("2030-01-08"), "NOT_JSON".to_owned()),
            ]
        );
        assert_eq!(fetched.told.len(), 2);
        assert_eq!(fetched.told[1].date, day("2030-01-10"));
    }
}
