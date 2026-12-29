//! What differs between the markets whose minutes are kept, said once: when a market is
//! closed. (The width of a pip and the list of pairs are the currency market's own, in
//! relation.rs.)

const HOUR_MS: i64 = 3_600_000;
const MINUTE_MS: i64 = 60_000;
const WEEK_MS: i64 = 7 * 24 * HOUR_MS;

/// The time into the week of Japan at `ms` (UTC milliseconds), counted from Monday 00:00.
fn in_week(ms: i64) -> i64 {
    // 1970-01-01 was a Thursday.
    (ms + 9 * HOUR_MS + 3 * 24 * HOUR_MS).rem_euclid(WEEK_MS)
}

/// A market by the hours it keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Market {
    /// Currency pairs: closed for the weekend, from Saturday 06:00 to Monday 07:00 in Japan.
    /// The source keeps sending the last rate through it, and the bars it took itself have no
    /// minute there (seen on four weekends of November 2026, standard time in the United
    /// States; whether the hours move with daylight time there is not confirmed, qql.md
    /// 2.9e).
    Fx,
    /// Crypto assets: open every day and hour but for the weekly maintenance, Saturday 09:00
    /// to 11:00 in Japan, and the ten minutes after it in which only cancels are taken. The
    /// venue says these hours can move and adds maintenance without notice: its own status
    /// is the word on whether an order can be sent, and these hours are what is expected.
    Crypto,
}

impl Market {
    /// The part of Japan's week (from Monday 00:00) the market is open in: `(opens, closes)`.
    /// The market is closed from `closes` round the end of the week to `opens`.
    fn open_part(self) -> (i64, i64) {
        match self {
            Market::Fx => (7 * HOUR_MS, (5 * 24 + 6) * HOUR_MS),
            Market::Crypto => (
                (5 * 24 + 11) * HOUR_MS + 10 * MINUTE_MS - WEEK_MS,
                (5 * 24 + 9) * HOUR_MS,
            ),
        }
    }

    /// When the market opens again (UTC milliseconds), while it is closed at `ms`; none while
    /// it is open.
    pub fn opens_at(self, ms: i64) -> Option<i64> {
        let (opens, closes) = self.open_part();
        let at = in_week(ms);
        // The closed hours as one stretch that begins at `closes` of this week or the last.
        let since = (at - closes).rem_euclid(WEEK_MS);
        let length = (opens - closes).rem_euclid(WEEK_MS);
        (since < length).then(|| ms + length - since)
    }

    /// The hours the market is closed in every week: the first instant of one such stretch
    /// (UTC milliseconds; the others are whole weeks from it) and how long it lasts.
    pub fn closed_weekly(self) -> (i64, i64) {
        let (opens, closes) = self.open_part();
        // `in_week` counts from Monday 00:00 in Japan; 1970-01-05 was a Monday.
        let monday = 4 * 24 * HOUR_MS - 9 * HOUR_MS;
        (monday + closes, (opens - closes).rem_euclid(WEEK_MS))
    }

    /// Whether the market is closed at `ms` (UTC milliseconds).
    pub fn closed(self, ms: i64) -> bool {
        self.opens_at(ms).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-11-23 00:00 in Japan, a Monday (UTC milliseconds).
    const MONDAY: i64 = 1795359600000;

    fn at(day: i64, hour: i64, minute: i64) -> i64 {
        MONDAY + day * 24 * HOUR_MS + hour * HOUR_MS + minute * MINUTE_MS
    }

    #[test]
    fn the_week_is_counted_from_monday_in_japan() {
        assert_eq!(in_week(MONDAY), 0);
        assert_eq!(in_week(MONDAY - 1), WEEK_MS - 1);
    }

    #[test]
    fn currencies_are_closed_from_saturday_morning_to_monday_morning() {
        let fx = Market::Fx;
        assert_eq!(fx.opens_at(at(0, 0, 0)), Some(at(0, 7, 0)));
        assert_eq!(fx.opens_at(at(0, 6, 59)), Some(at(0, 7, 0)));
        assert_eq!(fx.opens_at(at(0, 7, 0)), None);
        assert_eq!(fx.opens_at(at(5, 5, 59)), None);
        assert_eq!(fx.opens_at(at(5, 6, 0)), Some(at(7, 7, 0)));
        assert_eq!(fx.opens_at(at(6, 12, 0)), Some(at(7, 7, 0)));
        assert!(!fx.closed(at(2, 3, 0)));
    }

    #[test]
    fn crypto_assets_are_closed_only_for_the_maintenance_of_saturday() {
        let crypto = Market::Crypto;
        for (day, hour) in [(0, 0), (0, 6), (4, 23), (5, 6), (6, 12)] {
            assert_eq!(crypto.opens_at(at(day, hour, 0)), None, "{day} {hour}");
        }
        assert_eq!(crypto.opens_at(at(5, 8, 59)), None);
        assert_eq!(crypto.opens_at(at(5, 9, 0)), Some(at(5, 11, 10)));
        assert_eq!(crypto.opens_at(at(5, 11, 9)), Some(at(5, 11, 10)));
        assert_eq!(crypto.opens_at(at(5, 11, 10)), None);
    }

    /// The weekly stretch is closed from its first instant to its end, in every week.
    #[test]
    fn the_weekly_closed_hours_are_those_closed_tells() {
        for market in [Market::Fx, Market::Crypto] {
            let (first, length) = market.closed_weekly();
            for week in [0, 1, 2960] {
                let at = first + week * WEEK_MS;
                assert!(!market.closed(at - 1), "{market:?}");
                assert!(market.closed(at), "{market:?}");
                assert!(market.closed(at + length - 1), "{market:?}");
                assert!(!market.closed(at + length), "{market:?}");
                assert_eq!(market.opens_at(at), Some(at + length));
            }
        }
    }
}
