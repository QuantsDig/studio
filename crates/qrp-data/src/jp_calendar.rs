//! The Tokyo Stock Exchange's trading days by rule (docs/spec/time.md §6): weekends, the
//! national holidays of Japan (the law's rules, with the few one-off changes), and the
//! exchange's own year-end and new-year closure (31 December, 1 to 3 January).
//!
//! It is a pure function of the date, so the same day gives the same answer in a backtest and in
//! the daily judgement, and it reaches ahead as far as the rules do (a calendar fetched from the
//! provider ends at the last day with prices). Where it can differ from the exchange: a day the
//! exchange closes or opens outside these rules, and a change of the law after 2026. It covers
//! the years 2000 to 2099; outside them it answers `None` (unknown).

use std::collections::BTreeSet;
use std::sync::OnceLock;

use crate::Date;

const FIRST_YEAR: i32 = 2000;
const LAST_YEAR: i32 = 2099;

/// Monday is 0 (1970-01-01 was a Thursday).
fn weekday(date: Date) -> i32 {
    (date.0 + 3).rem_euclid(7)
}

fn day(year: i32, month: u32, day: u32) -> Date {
    Date::from_ymd(year, month, day).expect("a valid date")
}

/// The `n`th Monday (1-based) of a month.
fn nth_monday(year: i32, month: u32, n: i32) -> Date {
    let first = day(year, month, 1);
    let to_monday = (7 - weekday(first)).rem_euclid(7);
    Date(first.0 + to_monday + 7 * (n - 1))
}

/// The day of March of the vernal equinox and of September of the autumnal equinox (the
/// approximation of the National Astronomical Observatory's table, valid 1980 to 2099).
fn equinox(year: i32, base: f64) -> u32 {
    let y = f64::from(year - 1980);
    (base + 0.242_194 * y - (y / 4.0).floor()).floor() as u32
}

/// The national holidays of `year` (with the substitute holidays and the days between two
/// holidays), not the exchange's own closure.
fn national_holidays(year: i32) -> BTreeSet<Date> {
    let mut base: BTreeSet<Date> = BTreeSet::new();
    let mut add = |date: Date| {
        base.insert(date);
    };
    add(day(year, 1, 1));
    add(nth_monday(year, 1, 2)); // 成人の日
    add(day(year, 2, 11)); // 建国記念の日
    match year {
        2020.. => add(day(year, 2, 23)), // 天皇誕生日
        1989..=2018 => add(day(year, 12, 23)),
        _ => {}
    }
    add(day(year, 3, equinox(year, 20.8431))); // 春分の日
    add(day(year, 4, 29)); // 昭和の日(2006年までは、みどりの日)
    add(day(year, 5, 3)); // 憲法記念日
    if year >= 2007 {
        add(day(year, 5, 4)); // みどりの日(2006年までは、5月4日は下の「国民の休日」)
    }
    add(day(year, 5, 5)); // こどもの日
    // 海の日・スポーツの日・山の日は、2020年と2021年だけ競技会のために動いた。
    match year {
        2020 => {
            add(day(year, 7, 23));
            add(day(year, 7, 24));
            add(day(year, 8, 10));
        }
        2021 => {
            add(day(year, 7, 22));
            add(day(year, 7, 23));
            add(day(year, 8, 8));
        }
        _ => {
            add(if year >= 2003 {
                nth_monday(year, 7, 3)
            } else {
                day(year, 7, 20)
            }); // 海の日
            if year >= 2016 {
                add(day(year, 8, 11)); // 山の日
            }
            add(nth_monday(year, 10, 2)); // 体育の日・スポーツの日
        }
    }
    add(if year >= 2003 {
        nth_monday(year, 9, 3)
    } else {
        day(year, 9, 15)
    }); // 敬老の日
    add(day(year, 9, equinox(year, 23.2488))); // 秋分の日
    add(day(year, 11, 3)); // 文化の日
    add(day(year, 11, 23)); // 勤労感謝の日
    if year == 2019 {
        add(day(year, 5, 1)); // 即位の日
        add(day(year, 10, 22)); // 即位礼正殿の儀
    }
    let mut all = base.clone();
    // 振替休日: a holiday on a Sunday moves to the next day that is not a holiday (before 2007,
    // to the next day only if it is not one).
    for &date in &base {
        if weekday(date) == 6 {
            let mut next = Date(date.0 + 1);
            if year >= 2007 {
                while all.contains(&next) {
                    next = Date(next.0 + 1);
                }
                all.insert(next);
            } else if !all.contains(&next) {
                all.insert(next);
            }
        }
    }
    // 国民の休日: a day that is not a Sunday between two holidays.
    for &date in &base {
        let after = Date(date.0 + 2);
        let between = Date(date.0 + 1);
        if base.contains(&after) && !all.contains(&between) && weekday(between) != 6 {
            all.insert(between);
        }
    }
    all
}

/// Whether the exchange is closed on `date` by its own year-end and new-year closure.
fn year_end_closure(date: Date) -> bool {
    let (_, month, d) = date.ymd();
    (month == 12 && d == 31) || (month == 1 && (1..=3).contains(&d))
}

/// For each day from 2000-01-01 on: the number of trading days up to and including it.
fn table() -> &'static Vec<i32> {
    static TABLE: OnceLock<Vec<i32>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut cumulative: Vec<i32> = Vec::with_capacity(36_600);
        let mut count = 0;
        for year in FIRST_YEAR..=LAST_YEAR {
            let holidays = national_holidays(year);
            let mut date = day(year, 1, 1);
            while date.ymd().0 == year {
                let closed =
                    weekday(date) >= 5 || holidays.contains(&date) || year_end_closure(date);
                if !closed {
                    count += 1;
                }
                cumulative.push(count);
                date = date.next();
            }
        }
        cumulative
    })
}

fn index(date: Date) -> Option<usize> {
    let first = day(FIRST_YEAR, 1, 1);
    let last = day(LAST_YEAR, 12, 31);
    (first <= date && date <= last).then(|| (date.0 - first.0) as usize)
}

/// Whether `date` is a trading day by the rules; `None` outside the years 2000 to 2099.
pub fn is_session(date: Date) -> Option<bool> {
    let i = index(date)?;
    let table = table();
    let before = if i == 0 { 0 } else { table[i - 1] };
    Some(table[i] > before)
}

/// The trading days from `from` (not counted) through the first trading day on or after `to`:
/// 0 when `to` is `from`, 1 when `to` is the next trading day (or a non-trading day that the next
/// trading day follows). `None` when a day is outside the years 2000 to 2099 or `to` is before
/// `from`.
pub fn sessions_until(from: Date, to: Date) -> Option<i32> {
    if to < from {
        return None;
    }
    let table = table();
    let (i, j) = (index(from)?, index(to)?);
    let after_to = i32::from(!is_session(to)?);
    Some(table[j] - table[i] + after_to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    /// The exchange's closed weekdays of a year, as month-day pairs.
    fn closed_weekdays(year: i32) -> Vec<String> {
        let mut out = Vec::new();
        let mut date = day(year, 1, 1);
        while date.ymd().0 == year {
            if weekday(date) < 5 && !is_session(date).unwrap() {
                let (_, m, dd) = date.ymd();
                out.push(format!("{m:02}-{dd:02}"));
            }
            date = date.next();
        }
        out
    }

    fn expect(year: i32, days: &[&str]) {
        assert_eq!(closed_weekdays(year), days, "{year}");
    }

    #[test]
    fn the_closed_weekdays_follow_the_law_and_the_exchange() {
        // 振替休日・国民の休日・年末年始を含む、平日の休業日。
        expect(
            2021,
            &[
                "01-01", "01-11", "02-11", "02-23", "04-29", "05-03", "05-04", "05-05", "07-22",
                "07-23", "08-09", "09-20", "09-23", "11-03", "11-23", "12-31",
            ],
        );
        expect(
            2022,
            &[
                "01-03", "01-10", "02-11", "02-23", "03-21", "04-29", "05-03", "05-04", "05-05",
                "07-18", "08-11", "09-19", "09-23", "10-10", "11-03", "11-23",
            ],
        );
        expect(
            2024,
            &[
                "01-01", "01-02", "01-03", "01-08", "02-12", "02-23", "03-20", "04-29", "05-03",
                "05-06", "07-15", "08-12", "09-16", "09-23", "10-14", "11-04", "12-31",
            ],
        );
        expect(
            2025,
            &[
                "01-01", "01-02", "01-03", "01-13", "02-11", "02-24", "03-20", "04-29", "05-05",
                "05-06", "07-21", "08-11", "09-15", "09-23", "10-13", "11-03", "11-24", "12-31",
            ],
        );
        expect(
            2026,
            &[
                "01-01", "01-02", "01-12", "02-11", "02-23", "03-20", "04-29", "05-04", "05-05",
                "05-06", "07-20", "08-11", "09-21", "09-22", "09-23", "10-12", "11-03", "11-23",
                "12-31",
            ],
        );
        expect(
            2027,
            &[
                "01-01", "01-11", "02-11", "02-23", "03-22", "04-29", "05-03", "05-04", "05-05",
                "07-19", "08-11", "09-20", "09-23", "10-11", "11-03", "11-23", "12-31",
            ],
        );
    }

    #[test]
    fn the_golden_week_of_the_new_emperor_is_ten_days() {
        // 2019-04-27 (Sat) to 2019-05-06 (Mon): 4/30, 5/1 (即位の日), 5/2 (国民の休日) included.
        for date in [
            "2019-04-29",
            "2019-04-30",
            "2019-05-01",
            "2019-05-02",
            "2019-05-03",
            "2019-05-06",
        ] {
            assert_eq!(is_session(d(date)), Some(false), "{date}");
        }
        assert_eq!(is_session(d("2019-04-26")), Some(true));
        assert_eq!(is_session(d("2019-05-07")), Some(true));
    }

    #[test]
    fn the_sessions_until_a_day_count_the_day_itself_as_zero() {
        // 2026-09-18 (Fri) -> 2026-09-24 (Thu): 21, 22, 23 are closed, so 24 is the next session.
        assert_eq!(sessions_until(d("2026-09-18"), d("2026-09-18")), Some(0));
        assert_eq!(sessions_until(d("2026-09-18"), d("2026-09-24")), Some(1));
        // A weekend date counts through the session that follows it.
        assert_eq!(sessions_until(d("2026-11-13"), d("2026-11-14")), Some(1));
        assert_eq!(sessions_until(d("2026-11-13"), d("2026-11-16")), Some(1));
        // The week of the autumn holidays: 18 (Fri) to 28 (Mon): 24, 25, 28.
        assert_eq!(sessions_until(d("2026-09-18"), d("2026-09-28")), Some(3));
        // Before the day: unknown.
        assert_eq!(sessions_until(d("2026-09-18"), d("2026-09-17")), None);
    }

    #[test]
    fn outside_the_covered_years_it_does_not_answer() {
        assert_eq!(is_session(d("1999-12-31")), None);
        assert_eq!(is_session(d("2100-01-04")), None);
        assert_eq!(sessions_until(d("2099-12-30"), d("2100-01-05")), None);
        assert_eq!(is_session(d("2000-01-04")), Some(true));
    }
}
