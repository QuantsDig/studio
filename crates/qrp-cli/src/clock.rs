//! Wall-clock helpers: UTC timestamps for records, and the JST day and hour that the daily
//! fetch is scheduled by (JST has no daylight saving time, so it is UTC+9 throughout).

use std::time::{SystemTime, UNIX_EPOCH};

use qrp_data::Date;

const JST_OFFSET_SECS: i64 = 9 * 3600;
const DAY_SECS: i64 = 86_400;

/// Seconds since the Unix epoch.
pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Milliseconds since the Unix epoch.
pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// `secs` as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn utc_timestamp(secs: i64) -> String {
    let day = Date(secs.div_euclid(DAY_SECS) as i32);
    let rest = secs.rem_euclid(DAY_SECS);
    format!(
        "{day}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// Seconds since the Unix epoch of a `YYYY-MM-DDTHH:MM:SSZ` text ([`utc_timestamp`]'s form).
pub fn parse_utc_timestamp(text: &str) -> Option<i64> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let mut parts = time.split(':').map(|part| part.parse::<i64>().ok());
    let (hour, minute, second) = (parts.next()??, parts.next()??, parts.next()??);
    Some(i64::from(Date::parse(date)?.0) * DAY_SECS + hour * 3600 + minute * 60 + second)
}

/// The current time as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn now_utc() -> String {
    utc_timestamp(now_secs())
}

/// The JST calendar day and hour (0..=23) of `secs`.
pub fn jst_day_hour(secs: i64) -> (Date, u32) {
    let local = secs + JST_OFFSET_SECS;
    (
        Date(local.div_euclid(DAY_SECS) as i32),
        (local.rem_euclid(DAY_SECS) / 3600) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_utc_and_splits_jst() {
        // 2024-01-04T10:00:00Z is 19:00 JST on 2024-01-04.
        let secs = 1_704_362_400;
        assert_eq!(utc_timestamp(secs), "2024-01-04T10:00:00Z");
        assert_eq!(parse_utc_timestamp("2024-01-04T10:00:00Z"), Some(secs));
        assert_eq!(parse_utc_timestamp("2024-01-04 10:00"), None);
        assert_eq!(jst_day_hour(secs), (Date::parse("2024-01-04").unwrap(), 19));
        // 2024-01-04T15:00:00Z is already 2024-01-05 00:00 JST.
        assert_eq!(
            jst_day_hour(secs + 5 * 3600),
            (Date::parse("2024-01-05").unwrap(), 0)
        );
    }
}
