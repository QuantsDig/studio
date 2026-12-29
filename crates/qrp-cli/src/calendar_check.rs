//! `quantsdig calendar-check`: the exchange's rule calendar ([`qrp_data::jp_is_session`], used by
//! `earnings_in_sessions`, docs/spec/time.md §6) against the calendar the Data Plane holds
//! (J-Quants `markets/calendar`), day by day. Only reads.

use std::io::Write;

use qrp_data::{Date, jp_is_session};

use crate::error::{Error, Result};
use crate::home::Home;

/// Days shown unless `--limit` says otherwise.
const DEFAULT_LIMIT: usize = 50;

/// The days of the Lake's calendar the rule calendar does not agree on.
#[derive(Debug, PartialEq)]
pub struct Report {
    pub first: Option<Date>,
    pub last: Option<Date>,
    pub days: usize,
    /// Days outside the years the rule calendar covers (not compared).
    pub uncovered: usize,
    /// `(day, lake division, the rule says it is a trading day)`.
    pub differing: Vec<(Date, u8, bool)>,
}

/// Compares `(day, HolDiv)` rows: a trading day is `HolDiv` 1 or 2.
pub fn compare(days: &[(Date, u8)]) -> Report {
    let mut report = Report {
        first: days.first().map(|d| d.0),
        last: days.last().map(|d| d.0),
        days: days.len(),
        uncovered: 0,
        differing: Vec::new(),
    };
    for &(date, division) in days {
        let lake = division == 1 || division == 2;
        match jp_is_session(date) {
            None => report.uncovered += 1,
            Some(rule) if rule != lake => report.differing.push((date, division, rule)),
            Some(_) => {}
        }
    }
    report
}

/// `calendar-check [--limit <n>]`.
pub fn run(args: &[&str], out: &mut dyn Write) -> Result<()> {
    let usage = || Error::Op("usage: quantsdig calendar-check [--limit <n>]".into());
    let mut limit = DEFAULT_LIMIT;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        match (*flag, it.next()) {
            ("--limit", Some(value)) => limit = value.parse().map_err(|_| usage())?,
            _ => return Err(usage()),
        }
    }
    let home = Home::resolve()?;
    let data_root = home.data_root();
    if !data_root.is_dir() {
        return Err(Error::Op(format!(
            "no data root at {} (run `quantsdig install <dist-dir>` first)",
            data_root.display()
        )));
    }
    let view = qrp_data::DataPlane::new(&data_root)
        .open_view()
        .map_err(|e| Error::Op(format!("data plane: {e}")))?;
    let mut days: Vec<(Date, u8)> = Vec::new();
    for chunk in view.calendar(Date(i32::MIN), Date(i32::MAX)) {
        let columns = qrp_data::CalendarColumns::new(&chunk);
        days.extend(
            columns
                .session_dates
                .iter()
                .zip(columns.division.iter())
                .map(|(d, v)| (Date(*d), *v)),
        );
    }
    let report = compare(&days);
    let (Some(first), Some(last)) = (report.first, report.last) else {
        writeln!(out, "calendar-check: the Data Plane holds no calendar")
            .map_err(|e| Error::Io("write".into(), e))?;
        return Ok(());
    };
    let mut text = format!(
        "calendar-check: the Data Plane's calendar {first}..{last}, {} days; the rule calendar (time.md §6) differs on {} of {} compared days{}\n",
        report.days,
        report.differing.len(),
        report.days - report.uncovered,
        if report.uncovered > 0 {
            format!(" ({} outside 2000 to 2099 not compared)", report.uncovered)
        } else {
            String::new()
        },
    );
    for (date, division, rule) in report.differing.iter().take(limit) {
        text.push_str(&format!(
            "  {date}  lake HolDiv {division}  rule: {}\n",
            if *rule { "trading day" } else { "closed" }
        ));
    }
    if report.differing.len() > limit {
        text.push_str(&format!(
            "  … {} more (--limit <n>)\n",
            report.differing.len() - limit
        ));
    }
    out.write_all(text.as_bytes())
        .map_err(|e| Error::Io("write".into(), e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    #[test]
    fn days_the_rule_calendar_disagrees_on_are_listed() {
        let days = [
            (d("2026-09-18"), 1),
            (d("2026-09-19"), 0),
            // The rule says 敬老の日 (closed); the Lake says it was a trading day.
            (d("2026-09-21"), 1),
            // The rule says a weekday is open; the Lake says closed (a special closure).
            (d("2026-09-24"), 0),
            (d("2099-12-31"), 0),
            (d("2100-01-05"), 1),
        ];
        let report = compare(&days);
        assert_eq!(report.uncovered, 1);
        assert_eq!(
            report.differing,
            vec![(d("2026-09-21"), 1, false), (d("2026-09-24"), 0, true)]
        );
        assert_eq!(compare(&[]).first, None);
    }
}
