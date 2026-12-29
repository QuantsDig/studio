//! The `fins` rows: what an instrument's disclosures (J-Quants `fins/summary`) tell from
//! each session on (docs/spec/data.md §4.10).
//!
//! A disclosure takes effect at the first session whose judgment (after its close) can use
//! it: its own day when it is a session and the disclosure is before that day's close
//! ([`cutoff_minute`]), else the next session. Each instrument has a row at every session at which a disclosure takes
//! effect, holding everything known then (the latest results and forecast carried from the
//! row before), so that a reader takes the row in effect each day and nothing else.

use std::collections::{BTreeMap, HashMap};

use crate::jquants::{Disclosure, Figures};
use crate::relation::{
    FINS_CASH_FLOWS, FINS_COUNT, FINS_DISCLOSURE, FINS_SCHEDULE, FINS_STATEMENT, FinsColumns,
    FinsRow, InstrumentKey,
};
use crate::store::View;

/// A disclosure at or after the TSE's close (15:30 JST since 2024-11-05, when most results
/// are disclosed; 15:00 before) is used from the next session, even when J-Quants serves it
/// by the evening (ユーザー決定 2026-10-27, 案A): a judgment on the day's close cannot have
/// read it. A disclosure without a time counts as after it.
pub(crate) const CUTOFF_MINUTE: u16 = 15 * 60 + 30;

/// The close before 2024-11-05 ([`CUTOFF_MINUTE`]).
const CUTOFF_MINUTE_BEFORE_EXTENSION: u16 = 15 * 60;

/// 2024-11-05, the first session with the close at 15:30 (days since the epoch).
const CLOSE_EXTENDED_FROM: i32 = 20_032;

/// The minute of the TSE's close on `date` (days since the epoch).
pub(crate) fn cutoff_minute(date: i32) -> u16 {
    if date >= CLOSE_EXTENDED_FROM {
        CUTOFF_MINUTE
    } else {
        CUTOFF_MINUTE_BEFORE_EXTENSION
    }
}

/// How many days a fiscal year end may lie before another one for its results to be "the
/// same period a year before" (a year, give or take a changed month end).
const YEAR_BEFORE: std::ops::RangeInclusive<i32> = 350..=380;

/// Whether a disclosure on `date` (days since the epoch) at `minute` takes effect at
/// `session`, whose previous session is `previous` (`None`: every day up to `session`).
pub(crate) fn takes_effect(
    date: i32,
    minute: Option<u16>,
    session: i32,
    previous: Option<i32>,
) -> bool {
    let before_cutoff = minute.is_some_and(|m| m < cutoff_minute(date));
    if date == session {
        return before_cutoff;
    }
    if date > session {
        return false;
    }
    match previous {
        None => true,
        Some(previous) => date > previous || (date == previous && !before_cutoff),
    }
}

/// `now / before - 1` when both are known and `before` is positive.
fn change(now: Option<f64>, before: Option<f64>) -> Option<f64> {
    match (now, before) {
        (Some(now), Some(before)) if before > 0.0 => Some(now / before - 1.0),
        _ => None,
    }
}

/// The figures' positions in [`crate::relation::FINS_NUMBERS`].
const RESULTS: usize = 0;
const GROWTH: usize = 4;
const VS_FORECAST: usize = 7;
const FORECAST: usize = 9;
const REVISION: usize = 13;
/// Equity, total assets and book value per share, then the return on equity of the latest
/// full-year results, the dividend of the latest full-year results and the dividend forecast.
const POSITION: usize = 15;
const BPS: usize = 17;
const ROE: usize = 18;
const DIVIDEND: usize = 19;
const F_DIVIDEND: usize = 20;
/// Operating profit and profit in [`Figures`].
const OP: usize = 1;
const NP: usize = 2;

/// The row in effect from a session: `before` holds the instrument's rows in effect before
/// it, in date order, and `disclosures` those taking effect at it, in TDnet order. The latest
/// results and the latest forecast among `disclosures` replace those of the row before.
pub(crate) fn row(before: &[(i32, FinsRow)], disclosures: &[&Disclosure]) -> FinsRow {
    let previous = before
        .last()
        .map(|(_, row)| row.clone())
        .unwrap_or_default();
    let mut row = previous.clone();
    // The announced dates of the quarters' results: the latest row of each quarter gives it
    // (undecided: none). `disclosure_row` tells whether a financial disclosure is here.
    for schedule in disclosures.iter().filter_map(|d| d.schedule) {
        row.numbers[FINS_SCHEDULE + schedule.slot] = schedule.date.map(f64::from);
    }
    let disclosed = disclosures.iter().any(|d| d.schedule.is_none());
    row.numbers[FINS_DISCLOSURE] = Some(f64::from(u8::from(disclosed)));
    // The latest disclosure that states a figure gives it; equity and total assets come from
    // the same one, so that they stay a pair. A figure no disclosure states since stays as it
    // was: the last balance sheet or dividend a company stated, not a guess.
    if let Some(position) = disclosures
        .iter()
        .rev()
        .map(|d| d.position)
        .find(|p| p.equity.is_some() || p.assets.is_some())
    {
        row.numbers[POSITION] = position.equity;
        row.numbers[POSITION + 1] = position.assets;
    }
    for (at, figure) in [
        (
            BPS,
            (|d: &Disclosure| d.position.bps) as fn(&Disclosure) -> Option<f64>,
        ),
        (DIVIDEND, |d| d.position.dividend),
        (F_DIVIDEND, |d| d.forecast_dividend),
    ] {
        if let Some(value) = disclosures.iter().rev().find_map(|d| figure(d)) {
            row.numbers[at] = Some(value);
        }
    }
    if let Some((disclosure, results)) = disclosures
        .iter()
        .rev()
        .find_map(|d| d.results.as_ref().map(|r| (d, r)))
    {
        // The return on equity of the full-year results: their profit over the equity at the
        // end of that year (the same statement). Quarters leave it as the full year's.
        if results.period == "FY" {
            row.numbers[ROE] = match (results.figures[NP], disclosure.position.equity) {
                (Some(profit), Some(equity)) if equity > 0.0 => Some(profit / equity),
                _ => None,
            };
            // The cash flows of the full-year results, as that statement states them (the
            // form of the summary gives them for the full year only; a quarter's, if a
            // company states one, is of another length and is not put in their place).
            let stated = disclosure.position.cash_flows;
            row.numbers[FINS_CASH_FLOWS..FINS_CASH_FLOWS + stated.len()].copy_from_slice(&stated);
        }
        let fy_end = results.fy_end.0;
        let year_before = before.iter().rev().map(|(_, row)| row).find(|row| {
            row.period.as_deref() == Some(results.period.as_str())
                && row
                    .fy_end
                    .is_some_and(|end| YEAR_BEFORE.contains(&(fy_end - end)))
        });
        // What the statement says of itself. Each statement of the same period and fiscal year
        // as the one before (the row's, then those of this session in order) is one more
        // restatement; another period or year starts again at 0. A row from before the column
        // does not know its count, and stays unknown rather than starting a guess.
        let mut key = previous.period.as_deref().zip(previous.fy_end);
        let mut restated = previous.numbers[FINS_STATEMENT + 2];
        for each in disclosures.iter().filter_map(|d| d.results.as_ref()) {
            let this = (each.period.as_str(), each.fy_end.0);
            restated = if key == Some(this) {
                restated.map(|n| n + 1.0)
            } else {
                Some(0.0)
            };
            key = Some(this);
        }
        row.numbers[FINS_STATEMENT] = results.standard.map(f64::from);
        row.numbers[FINS_STATEMENT + 1] = results.consolidated.map(|c| f64::from(u8::from(c)));
        row.numbers[FINS_STATEMENT + 2] = restated;
        row.numbers[FINS_STATEMENT + 3] = results.statement_no;
        row.period = Some(results.period.clone());
        row.fy_end = Some(fy_end);
        set(&mut row.numbers, RESULTS, &results.figures);
        for k in 0..3 {
            row.numbers[GROWTH + k] = year_before
                .and_then(|before| change(results.figures[k], before.numbers[RESULTS + k]));
        }
        // The full-year results over the last forecast for that year.
        let forecast = (results.period == "FY" && previous.forecast_fy_end == Some(fy_end))
            .then_some(&previous);
        for (k, figure) in [OP, NP].into_iter().enumerate() {
            row.numbers[VS_FORECAST + k] = forecast
                .and_then(|f| change(results.figures[figure], f.numbers[FORECAST + figure]));
        }
    }
    if let Some(forecast) = disclosures.iter().rev().find_map(|d| d.forecast) {
        let fy_end = forecast.fy_end.0;
        let replaced = (previous.forecast_fy_end == Some(fy_end)).then_some(&previous);
        row.forecast_fy_end = Some(fy_end);
        set(&mut row.numbers, FORECAST, &forecast.figures);
        for (k, figure) in [OP, NP].into_iter().enumerate() {
            row.numbers[REVISION + k] = replaced
                .and_then(|p| change(forecast.figures[figure], p.numbers[FORECAST + figure]));
        }
    }
    row
}

fn set(numbers: &mut [Option<f64>; FINS_COUNT], at: usize, figures: &Figures) {
    numbers[at..at + figures.len()].copy_from_slice(figures);
}

/// Sorts disclosures by date, time (without a time last) and disclosure number: the order
/// [`Builder::session`] takes them in.
pub(crate) fn sort(disclosures: &mut [Disclosure]) {
    disclosures.sort_by(|a, b| {
        (a.date, a.minute.unwrap_or(u16::MAX), &a.number).cmp(&(
            b.date,
            b.minute.unwrap_or(u16::MAX),
            &b.number,
        ))
    });
}

/// Builds the `fins` rows of sessions in date order, reading each instrument's earlier rows
/// from the base view once and keeping the rows it builds for the later sessions.
pub(crate) struct Builder<'v> {
    /// `None` when there are no earlier rows (a Data Plane being upgraded to them).
    base: Option<&'v View>,
    base_ids: Vec<&'v str>,
    rows: HashMap<u32, Vec<(i32, FinsRow)>>,
    /// Disclosures of instruments the Data Plane does not know (not stored).
    pub ignored: usize,
}

impl<'v> Builder<'v> {
    /// Starts from the rows `rows` of each instrument (in date order), as if built by the
    /// sessions they come from (an upgrade that cannot build those sessions again).
    pub(crate) fn seed(&mut self, rows: HashMap<u32, Vec<(i32, FinsRow)>>) {
        self.rows = rows;
    }

    pub(crate) fn new(base: Option<&'v View>) -> Self {
        Builder {
            base,
            base_ids: base
                .map(|b| b.instrument_ids().collect())
                .unwrap_or_default(),
            rows: HashMap::new(),
            ignored: 0,
        }
    }

    fn rows(&mut self, instrument: u32) -> &mut Vec<(i32, FinsRow)> {
        let (base, ids) = (self.base, &self.base_ids);
        self.rows.entry(instrument).or_insert_with(|| {
            let (Some(base), Some(id)) = (base, ids.get(instrument as usize)) else {
                return Vec::new();
            };
            let selection = base.fins(&[id], crate::Date(i32::MIN + 1), crate::Date(i32::MAX));
            let mut rows = Vec::new();
            for chunk in selection.chunks(0) {
                let columns = FinsColumns::new(&chunk);
                for i in 0..chunk.len() {
                    rows.push((columns.session_dates[i], columns.row(i)));
                }
            }
            rows
        })
    }

    /// The rows of `session`, whose previous session is `previous`: one for each instrument
    /// with a disclosure taking effect then ([`takes_effect`]; `disclosures` sorted by
    /// [`sort`]), and a removal of each row the base view holds that day for any other
    /// instrument. Sessions must come in date order.
    pub(crate) fn session(
        &mut self,
        session: i32,
        previous: Option<i32>,
        disclosures: &[Disclosure],
        index: &dyn Fn(&str) -> Option<u32>,
    ) -> Vec<(InstrumentKey, Option<FinsRow>)> {
        let first = previous.unwrap_or(i32::MIN);
        let start = disclosures.partition_point(|d| d.date.0 < first);
        let end = disclosures.partition_point(|d| d.date.0 <= session);
        let mut taking: BTreeMap<u32, Vec<&Disclosure>> = BTreeMap::new();
        for disclosure in &disclosures[start..end] {
            if !takes_effect(disclosure.date.0, disclosure.minute, session, previous) {
                continue;
            }
            match index(&disclosure.instrument_id) {
                Some(i) => taking.entry(i).or_default().push(disclosure),
                None => self.ignored += 1,
            }
        }
        let mut staged = Vec::with_capacity(taking.len());
        // The base view's rows that day of instruments without a disclosure now.
        let stale: Vec<u32> = match self.base {
            Some(base) => {
                let day = crate::Date(session);
                let held = base.fins(&self.base_ids, day, day);
                (0..self.base_ids.len() as u32)
                    .filter(|i| {
                        !taking.contains_key(i) && held.chunks(*i as usize).next().is_some()
                    })
                    .collect()
            }
            None => Vec::new(),
        };
        for i in stale {
            self.rows(i).retain(|(date, _)| *date != session);
            staged.push(((i, session), None));
        }
        for (i, disclosures) in taking {
            let rows = self.rows(i);
            let at = rows.partition_point(|(date, _)| *date < session);
            let row = row(&rows[..at], &disclosures);
            if rows.get(at).is_some_and(|(date, _)| *date == session) {
                rows[at].1 = row.clone();
            } else {
                rows.insert(at, (session, row.clone()));
            }
            staged.push(((i, session), Some(row)));
        }
        staged
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::date::Date;
    use crate::jquants::{Forecast, Position, Results};

    fn day(text: &str) -> i32 {
        Date::parse(text).unwrap().0
    }

    #[test]
    fn the_cutoff_is_the_close_of_the_day() {
        assert_eq!(CLOSE_EXTENDED_FROM, day("2024-11-05"));
        // Before the extension the close was 15:00: a disclosure at 15:00..15:29 is after it.
        let (fri, tue) = (day("2024-11-01"), day("2024-11-05"));
        assert!(takes_effect(fri, Some(14 * 60 + 59), fri, None));
        assert!(!takes_effect(fri, Some(15 * 60), fri, None));
        assert!(!takes_effect(fri, Some(15 * 60 + 29), fri, None));
        assert!(takes_effect(fri, Some(15 * 60), tue, Some(fri)));
        // From 2024-11-05 the close is 15:30.
        assert!(takes_effect(tue, Some(15 * 60 + 29), tue, None));
        assert!(!takes_effect(tue, Some(15 * 60 + 30), tue, None));
    }

    #[test]
    fn a_disclosure_after_the_cutoff_takes_effect_at_the_next_session() {
        let (fri, mon) = (day("2026-10-23"), day("2026-10-26"));
        // Friday 15:00 → Friday; Friday 15:30 → Monday; Saturday → Monday; no time → Monday.
        assert!(takes_effect(fri, Some(15 * 60), fri, None));
        assert!(!takes_effect(fri, Some(CUTOFF_MINUTE), fri, None));
        assert!(takes_effect(fri, Some(CUTOFF_MINUTE), mon, Some(fri)));
        assert!(!takes_effect(fri, Some(15 * 60), mon, Some(fri)));
        assert!(takes_effect(fri + 1, Some(10 * 60), mon, Some(fri)));
        assert!(takes_effect(fri, None, mon, Some(fri)));
        assert!(!takes_effect(fri, None, fri, None));
        // Before the previous session, or after this one: not now.
        assert!(!takes_effect(fri - 1, Some(16 * 60), mon, Some(fri)));
        assert!(!takes_effect(mon, Some(16 * 60), mon, Some(fri)));
    }

    fn disclosure(
        results: Option<(&str, &str, Figures)>,
        forecast: Option<(&str, Figures)>,
    ) -> Disclosure {
        Disclosure {
            instrument_id: "JP_1301".into(),
            date: Date(0),
            minute: Some(15 * 60),
            number: "1".into(),
            results: results.map(|(period, end, figures)| Results {
                period: period.into(),
                fy_end: Date::parse(end).unwrap(),
                figures,
                standard: Some(1),
                consolidated: Some(true),
                statement_no: Some(1.0),
            }),
            position: Position::default(),
            forecast: forecast.map(|(end, figures)| Forecast {
                fy_end: Date::parse(end).unwrap(),
                figures,
            }),
            forecast_dividend: None,
            schedule: None,
        }
    }

    /// A statement of `period` of the year to `end` that says its standard, whether it is
    /// consolidated and its number.
    fn statement(period: &str, end: &str, no: f64, standard: u8, consolidated: bool) -> Disclosure {
        let mut d = disclosure(Some((period, end, [Some(1.0); 4])), None);
        let results = d.results.as_mut().unwrap();
        results.standard = Some(standard);
        results.consolidated = Some(consolidated);
        results.statement_no = Some(no);
        d
    }

    #[test]
    fn a_row_says_what_its_statement_is_and_counts_the_ones_that_followed_the_first() {
        let own = |row: &FinsRow| -> [Option<f64>; 4] {
            row.numbers[FINS_STATEMENT..FINS_STATEMENT + 4]
                .try_into()
                .unwrap()
        };
        // No results yet: nothing is said.
        assert_eq!(own(&row(&[], &[&disclosure(None, None)])), [None; 4]);
        // The first statement: IFRS, not consolidated, restated 0.
        let first = statement("FY", "2024-03-31", 20_240_425_000_001.0, 4, false);
        let a = row(&[], &[&first]);
        assert_eq!(
            own(&a),
            [Some(4.0), Some(0.0), Some(0.0), Some(20_240_425_000_001.0)]
        );
        // A statement of the same period and year in a later session: one restatement, and
        // the latest one's own number.
        let second = statement("FY", "2024-03-31", 20_240_430_000_002.0, 4, false);
        let b = row(&[(1, a.clone())], &[&second]);
        assert_eq!(
            own(&b),
            [Some(4.0), Some(0.0), Some(1.0), Some(20_240_430_000_002.0)]
        );
        // Two in one session count both; a forecast revision (no results) changes nothing.
        let third = statement("FY", "2024-03-31", 20_240_501_000_003.0, 4, true);
        let fourth = statement("FY", "2024-03-31", 20_240_501_000_004.0, 4, true);
        let revision = disclosure(None, Some(("2026-03-31", [Some(1.0); 4])));
        let c = row(&[(1, a.clone()), (2, b.clone())], &[&third, &fourth]);
        assert_eq!(
            own(&c),
            [Some(4.0), Some(1.0), Some(3.0), Some(20_240_501_000_004.0)]
        );
        assert_eq!(own(&row(&[(3, c.clone())], &[&revision])), own(&c));
        // Another period of the same year, and the same period of another year, begin again.
        let quarter = statement("1Q", "2025-03-31", 20_240_801_000_005.0, 1, true);
        let d = row(&[(3, c.clone())], &[&quarter]);
        assert_eq!(
            own(&d),
            [Some(1.0), Some(1.0), Some(0.0), Some(20_240_801_000_005.0)]
        );
        // A row from before the columns does not know its count: it stays unknown rather
        // than starting a guess, while the statement's own columns are said.
        let mut old = a.clone();
        old.numbers[FINS_STATEMENT..FINS_STATEMENT + 4].fill(None);
        let e = row(&[(1, old)], &[&second]);
        assert_eq!(
            own(&e),
            [Some(4.0), Some(0.0), None, Some(20_240_430_000_002.0)]
        );
        // A statement whose document type does not say stays unsaid, not guessed.
        let mut unsaid = statement("FY", "2024-03-31", 9.0, 4, true);
        let results = unsaid.results.as_mut().unwrap();
        (results.standard, results.consolidated, results.statement_no) = (None, None, None);
        assert_eq!(own(&row(&[], &[&unsaid]))[..2], [None, None]);
    }

    #[test]
    fn rows_carry_results_and_forecasts_and_measure_their_changes() {
        let fy = |sales: f64, op: f64, np: f64| [Some(sales), Some(op), Some(np), Some(np / 10.0)];
        // FY2024 results with the FY2025 forecast.
        let first = row(
            &[],
            &[&disclosure(
                Some(("FY", "2025-03-31", fy(1000.0, 100.0, 50.0))),
                Some(("2026-03-31", fy(1100.0, 120.0, 60.0))),
            )],
        );
        assert_eq!(first.period.as_deref(), Some("FY"));
        assert_eq!(first.numbers[..4], fy(1000.0, 100.0, 50.0));
        // Nothing to compare with yet.
        assert_eq!(first.numbers[4..9], [None; 5]);
        assert_eq!(first.forecast_fy_end, Some(day("2026-03-31")));
        assert_eq!(first.numbers[13..15], [None; 2]);
        let mut rows = vec![(10, first)];
        // An upward revision of the FY2025 forecast: the results stay.
        let revised = row(
            &rows,
            &[&disclosure(
                None,
                Some(("2026-03-31", fy(1100.0, 150.0, 66.0))),
            )],
        );
        assert_eq!(revised.numbers[..9], rows[0].1.numbers[..9]);
        assert_eq!(revised.numbers[13], Some(0.25));
        assert!((revised.numbers[14].unwrap() - 0.1).abs() < 1e-12);
        rows.push((20, revised));
        // FY2025 results: over FY2024 and over the last forecast; the FY2026 forecast is new.
        let results = row(
            &rows,
            &[&disclosure(
                Some(("FY", "2026-03-31", fy(1200.0, 165.0, 33.0))),
                Some(("2027-03-31", fy(1300.0, 170.0, 70.0))),
            )],
        );
        assert!((results.numbers[4].unwrap() - 0.2).abs() < 1e-12);
        assert!((results.numbers[5].unwrap() - 0.65).abs() < 1e-12);
        assert!((results.numbers[6].unwrap() + 0.34).abs() < 1e-12);
        assert!((results.numbers[7].unwrap() - 0.1).abs() < 1e-12);
        assert_eq!(results.numbers[8], Some(-0.5));
        assert_eq!(results.forecast_fy_end, Some(day("2027-03-31")));
        assert_eq!(results.numbers[13..15], [None; 2]);
        // A quarter: no comparison with a forecast, and no growth without the quarter a year
        // before.
        let quarter = row(
            &rows,
            &[&disclosure(
                Some(("1Q", "2026-03-31", fy(300.0, 40.0, 20.0))),
                None,
            )],
        );
        assert_eq!(quarter.numbers[4..9], [None; 5]);
        // A base of 0 or less gives no change.
        assert_eq!(change(Some(1.0), Some(0.0)), None);
        assert_eq!(change(Some(1.0), Some(-2.0)), None);
    }

    fn schedule(slot: usize, date: Option<&str>, published: &str) -> Disclosure {
        Disclosure {
            date: Date::parse(published).unwrap(),
            minute: Some(crate::jquants::SCHEDULE_MINUTE),
            number: format!("{slot}"),
            schedule: Some(crate::jquants::Schedule {
                slot,
                date: date.map(|d| Date::parse(d).unwrap().0),
            }),
            ..disclosure(None, None)
        }
    }

    #[test]
    fn a_schedule_replaces_the_date_of_its_quarter_and_marks_the_row() {
        let dates = |row: &FinsRow| -> Vec<Option<f64>> {
            row.numbers[FINS_SCHEDULE..FINS_DISCLOSURE].to_vec()
        };
        let day = |d: &str| Some(f64::from(Date::parse(d).unwrap().0));
        let first = row(
            &[],
            &[
                &schedule(0, Some("2026-08-07"), "2026-06-01"),
                &schedule(3, Some("2026-05-12"), "2026-06-01"),
            ],
        );
        assert_eq!(
            dates(&first),
            [day("2026-08-07"), None, None, day("2026-05-12")]
        );
        // A schedule alone is not a disclosure's row.
        assert_eq!(first.numbers[FINS_DISCLOSURE], Some(0.0));
        // The later row of a quarter replaces its date (undecided: none); the others stay.
        let second = row(&[(0, first.clone())], &[&schedule(0, None, "2026-06-20")]);
        assert_eq!(dates(&second), [None, None, None, day("2026-05-12")]);
        // A disclosure with a schedule makes a disclosure's row and leaves the dates.
        let both = row(
            &[(0, second)],
            &[
                &disclosure(Some(("FY", "2026-03-31", [Some(1.0); 4])), None),
                &schedule(1, Some("2026-11-06"), "2026-06-20"),
            ],
        );
        assert_eq!(both.numbers[FINS_DISCLOSURE], Some(1.0));
        assert_eq!(
            dates(&both),
            [None, day("2026-11-06"), None, day("2026-05-12")]
        );
        // The next row without a disclosure is not one.
        assert_eq!(
            row(&[(0, both)], &[&schedule(2, None, "2026-07-01")]).numbers[FINS_DISCLOSURE],
            Some(0.0)
        );
    }

    fn with_position(
        mut disclosure: Disclosure,
        position: Position,
        forecast_dividend: Option<f64>,
    ) -> Disclosure {
        disclosure.position = position;
        disclosure.forecast_dividend = forecast_dividend;
        disclosure
    }

    #[test]
    fn rows_carry_the_financial_position_and_dividends() {
        let fy = |np: f64| [Some(1000.0), Some(100.0), Some(np), Some(np / 10.0)];
        let full_year = |np: f64, equity: Option<f64>| {
            with_position(
                disclosure(Some(("FY", "2025-03-31", fy(np))), None),
                Position {
                    equity,
                    assets: Some(1000.0),
                    bps: Some(80.0),
                    dividend: Some(5.0),
                    cash_flows: [Some(70.0), Some(-30.0), Some(-20.0), Some(150.0)],
                },
                Some(6.0),
            )
        };
        // Full-year results: ROE is the profit over the equity of the same statement.
        let first = row(&[], &[&full_year(50.0, Some(500.0))]);
        assert_eq!(
            first.numbers[15..21],
            [
                Some(500.0),
                Some(1000.0),
                Some(80.0),
                Some(0.1),
                Some(5.0),
                Some(6.0)
            ]
        );
        // A quarter states no balance sheet or dividend: the last ones stay (and the full
        // year's ROE), while its results replace the cumulative figures.
        let quarter = disclosure(Some(("1Q", "2026-03-31", fy(30.0))), None);
        let rows = vec![(10, first.clone())];
        let after = row(&rows, &[&quarter]);
        assert_eq!(after.numbers[15..21], first.numbers[15..21]);
        assert_eq!(after.numbers[2], Some(30.0));
        // The cash flows are the full year's as stated, and a quarter leaves them.
        let cash = FINS_CASH_FLOWS..FINS_CASH_FLOWS + 4;
        assert_eq!(
            first.numbers[cash.clone()],
            [Some(70.0), Some(-30.0), Some(-20.0), Some(150.0)]
        );
        assert_eq!(after.numbers[cash.clone()], first.numbers[cash.clone()]);
        // A quarter that states them replaces equity with total assets as a pair, and
        // the book value; the ROE stays the full year's.
        let stated = with_position(
            disclosure(Some(("2Q", "2026-03-31", fy(40.0))), None),
            Position {
                equity: Some(600.0),
                assets: None,
                bps: None,
                dividend: None,
                cash_flows: [Some(1.0), None, None, Some(2.0)],
            },
            None,
        );
        let after = row(&rows, &[&stated]);
        assert_eq!(
            after.numbers[15..21],
            [
                Some(600.0),
                None,
                Some(80.0),
                Some(0.1),
                Some(5.0),
                Some(6.0)
            ]
        );
        // What a quarter states of its cash flows is of another length: not read.
        assert_eq!(after.numbers[cash.clone()], first.numbers[cash]);
        // A dividend forecast revision states the dividend only: earnings forecast stays.
        let revision = with_position(disclosure(None, None), Position::default(), Some(7.0));
        let after = row(&rows, &[&revision]);
        assert_eq!(after.numbers[20], Some(7.0));
        assert_eq!(after.numbers[15..20], first.numbers[15..20]);
        // Full-year results without equity (or with equity of 0 or less) give no ROE: not
        // the year before's.
        let unknown = row(&rows, &[&full_year(60.0, None)]);
        assert_eq!(unknown.numbers[18], None);
        let broke = row(&rows, &[&full_year(60.0, Some(-5.0))]);
        assert_eq!(broke.numbers[18], None);
    }
}
