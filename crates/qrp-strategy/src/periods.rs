//! Drawdown periods and the calendar-year table of one Preview (quantity-engine.md §5),
//! computed once from the valuations and fills as the day loop produces them. The API's
//! final result and the screen both read these values; nothing recomputes them.

use std::collections::BTreeMap;

use qrp_data::Date;
use qrp_engine::Moment;
use serde::{Deserialize, Serialize};

/// How many drawdown periods the summary keeps (the deepest first).
const DRAWDOWN_PERIODS: usize = 3;

/// One drawdown: from the valuation that last reached the running peak, through the
/// deepest valuation, to the first valuation back at or above that peak.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct DrawdownPeriod {
    /// `as_of` of the peak (the first valuation when the peak is the initial cash).
    pub peak: String,
    /// `as_of` of the deepest valuation (the first one when several are equally deep).
    pub trough: String,
    /// `as_of` of the first valuation with equity at or above the peak; null when the
    /// equity had not recovered by the last valuation.
    pub recovery: Option<String>,
    /// `(peak − trough equity) / peak`, a non-negative ratio.
    pub depth: f64,
    /// Calendar days from the peak to the recovery, or to the last valuation when
    /// unrecovered.
    pub days: u64,
}

/// One calendar year (of the valuations' Tokyo dates) within the period.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct YearRow {
    pub year: i32,
    /// `as_of` of the year's first and last valuation.
    pub first: String,
    pub last: String,
    /// The previous year's last equity (the initial cash for the first year).
    pub start_equity: f64,
    /// The year's last equity.
    pub end_equity: f64,
    /// `end_equity / start_equity − 1`.
    pub total_return: f64,
    /// The largest drawdown inside the year, the peak starting at `start_equity`.
    pub maximum_drawdown: f64,
    /// Fills whose session falls in the year.
    pub fills: u64,
}

struct Open {
    peak: Date,
    trough: Date,
    depth: f64,
}

struct Year {
    year: i32,
    first: Date,
    last: Date,
    start_equity: f64,
    end_equity: f64,
    peak: f64,
    maximum_drawdown: f64,
}

/// The running state; fed one valuation per observation day in order.
pub(crate) struct Periods {
    initial_cash: f64,
    peak: f64,
    peak_day: Option<Date>,
    open: Option<Open>,
    closed: Vec<DrawdownPeriod>,
    years: Vec<Year>,
    fills: BTreeMap<i32, u64>,
    last: Option<Date>,
}

fn as_of(day: Date) -> String {
    Moment::decision(day).to_string()
}

fn drawdown(peak: f64, equity: f64) -> f64 {
    if peak > 0.0 {
        ((peak - equity) / peak).max(0.0)
    } else {
        0.0
    }
}

impl Periods {
    pub(crate) fn new(initial_cash: f64) -> Periods {
        Periods {
            initial_cash,
            peak: initial_cash,
            peak_day: None,
            open: None,
            closed: Vec::new(),
            years: Vec::new(),
            fills: BTreeMap::new(),
            last: None,
        }
    }

    pub(crate) fn fill(&mut self, session: Date) {
        *self.fills.entry(session.ymd().0).or_default() += 1;
    }

    pub(crate) fn valuation(&mut self, day: Date, equity: f64) {
        if self.peak_day.is_none() || equity >= self.peak {
            if let Some(open) = self.open.take() {
                self.closed.push(DrawdownPeriod {
                    peak: as_of(open.peak),
                    trough: as_of(open.trough),
                    recovery: Some(as_of(day)),
                    depth: open.depth,
                    days: (day.0 - open.peak.0) as u64,
                });
            }
            self.peak = self.peak.max(equity);
            self.peak_day = Some(day);
        }
        let depth = drawdown(self.peak, equity);
        if depth > 0.0 {
            let peak = self.peak_day.expect("set above");
            let open = self.open.get_or_insert(Open {
                peak,
                trough: day,
                depth: 0.0,
            });
            if depth > open.depth {
                open.depth = depth;
                open.trough = day;
            }
        }

        let year = day.ymd().0;
        if self.years.last().is_none_or(|y| y.year != year) {
            let start = self
                .years
                .last()
                .map_or(self.initial_cash, |y| y.end_equity);
            self.years.push(Year {
                year,
                first: day,
                last: day,
                start_equity: start,
                end_equity: start,
                peak: start,
                maximum_drawdown: 0.0,
            });
        }
        let y = self.years.last_mut().expect("pushed");
        y.last = day;
        y.end_equity = equity;
        y.peak = y.peak.max(equity);
        y.maximum_drawdown = y.maximum_drawdown.max(drawdown(y.peak, equity));
        self.last = Some(day);
    }

    /// The deepest [`DRAWDOWN_PERIODS`] periods (deepest first, an earlier peak first on a
    /// tie) and the year rows in order.
    pub(crate) fn finish(mut self) -> (Vec<DrawdownPeriod>, Vec<YearRow>) {
        if let (Some(open), Some(last)) = (self.open.take(), self.last) {
            self.closed.push(DrawdownPeriod {
                peak: as_of(open.peak),
                trough: as_of(open.trough),
                recovery: None,
                depth: open.depth,
                days: (last.0 - open.peak.0) as u64,
            });
        }
        // `closed` is in peak order, and the sort is stable.
        let mut periods = self.closed;
        periods.sort_by(|a, b| b.depth.total_cmp(&a.depth));
        periods.truncate(DRAWDOWN_PERIODS);
        let years = self
            .years
            .into_iter()
            .map(|y| YearRow {
                year: y.year,
                first: as_of(y.first),
                last: as_of(y.last),
                start_equity: y.start_equity,
                end_equity: y.end_equity,
                total_return: y.end_equity / y.start_equity - 1.0,
                maximum_drawdown: y.maximum_drawdown,
                fills: self.fills.get(&y.year).copied().unwrap_or(0),
            })
            .collect();
        (periods, years)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    fn at(text: &str) -> String {
        format!("{text}T09:00:00Z")
    }

    fn run(
        initial: f64,
        points: &[(&str, f64)],
        fills: &[&str],
    ) -> (Vec<DrawdownPeriod>, Vec<YearRow>) {
        let mut p = Periods::new(initial);
        for f in fills {
            p.fill(day(f));
        }
        for (d, e) in points {
            p.valuation(day(d), *e);
        }
        p.finish()
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-12, "{a} != {b}");
    }

    /// Two recovered drawdowns and an unrecovered one, ranked by depth.
    ///
    /// 1000 → 1100 (peak 01-06) → 990 (−10%) → 1045 → 1100 (recovered 01-10, 4 days)
    /// → 1200 (peak 01-14) → 1140 (−5%) → 1200 (recovered 01-16, 2 days)
    /// → 900 (−25% from 1200 at 01-16) → 960, unrecovered at 01-20 (4 days).
    #[test]
    fn ranks_recovered_and_unrecovered_drawdowns() {
        let (periods, _) = run(
            1000.0,
            &[
                ("2025-01-06", 1100.0),
                ("2025-01-07", 990.0),
                ("2025-01-08", 1045.0),
                ("2025-01-10", 1100.0),
                ("2025-01-14", 1200.0),
                ("2025-01-15", 1140.0),
                ("2025-01-16", 1200.0),
                ("2025-01-17", 900.0),
                ("2025-01-20", 960.0),
            ],
            &[],
        );
        assert_eq!(periods.len(), 3);
        assert_eq!(periods[0].peak, at("2025-01-16"));
        assert_eq!(periods[0].trough, at("2025-01-17"));
        assert_eq!(periods[0].recovery, None);
        close(periods[0].depth, 0.25);
        assert_eq!(periods[0].days, 4);

        assert_eq!(periods[1].peak, at("2025-01-06"));
        assert_eq!(periods[1].trough, at("2025-01-07"));
        assert_eq!(periods[1].recovery, Some(at("2025-01-10")));
        close(periods[1].depth, 0.1);
        assert_eq!(periods[1].days, 4);

        assert_eq!(periods[2].peak, at("2025-01-14"));
        assert_eq!(periods[2].trough, at("2025-01-15"));
        assert_eq!(periods[2].recovery, Some(at("2025-01-16")));
        close(periods[2].depth, 0.05);
        assert_eq!(periods[2].days, 2);
    }

    /// The first valuation below the initial cash: the peak is the initial cash, dated at
    /// the first valuation (as `maximum_drawdown_peak`). Only the deepest three are kept,
    /// and an equally deep later period ranks after the earlier one.
    #[test]
    fn starts_below_the_initial_cash_and_keeps_three() {
        let (periods, _) = run(
            1000.0,
            &[
                ("2025-03-03", 800.0),  // −20% from the initial cash
                ("2025-03-04", 1000.0), // recovered
                ("2025-03-05", 900.0),  // −10%
                ("2025-03-06", 1000.0),
                ("2025-03-07", 950.0), // −5%
                ("2025-03-10", 1000.0),
                ("2025-03-11", 900.0), // −10% again
                ("2025-03-12", 1000.0),
            ],
            &[],
        );
        let summary: Vec<(String, f64)> =
            periods.iter().map(|p| (p.peak.clone(), p.depth)).collect();
        assert_eq!(summary.len(), 3);
        assert_eq!(summary[0].0, at("2025-03-03"));
        close(summary[0].1, 0.2);
        assert_eq!(periods[0].trough, at("2025-03-03"));
        assert_eq!(periods[0].days, 1);
        assert_eq!(summary[1].0, at("2025-03-04"));
        assert_eq!(summary[2].0, at("2025-03-10"));
        close(summary[2].1, 0.1);
    }

    #[test]
    fn no_drawdown_gives_no_period() {
        let (periods, years) = run(
            1000.0,
            &[("2025-01-06", 1000.0), ("2025-01-07", 1010.0)],
            &[],
        );
        assert!(periods.is_empty());
        assert_eq!(years.len(), 1);
        close(years[0].maximum_drawdown, 0.0);
    }

    /// Year boundary: 2024 starts from the initial cash, 2025 from 2024's last equity, and
    /// each year's drawdown restarts from that start; fills count by session year.
    ///
    /// 2024: 1000 → 1200 → 900 → 1100: return +10%, max DD (1200−900)/1200 = 25%.
    /// 2025: start 1100 → 1045 → 1210: return +10%, max DD (1100−1045)/1100 = 5%.
    /// The drawdown from 1200 (2024-12-26) recovers on 2025-01-07 (12 days).
    #[test]
    fn splits_years_at_the_boundary() {
        let (periods, years) = run(
            1000.0,
            &[
                ("2024-12-25", 1000.0),
                ("2024-12-26", 1200.0),
                ("2024-12-27", 900.0),
                ("2024-12-30", 1100.0),
                ("2025-01-06", 1045.0),
                ("2025-01-07", 1210.0),
            ],
            &[
                "2024-12-26",
                "2024-12-30",
                "2025-01-06",
                "2025-01-06",
                "2025-01-07",
            ],
        );
        assert_eq!(years.len(), 2);
        let y = &years[0];
        assert_eq!(
            (y.year, y.first.as_str(), y.last.as_str()),
            (2024, "2024-12-25T09:00:00Z", "2024-12-30T09:00:00Z")
        );
        close(y.start_equity, 1000.0);
        close(y.end_equity, 1100.0);
        close(y.total_return, 0.1);
        close(y.maximum_drawdown, 0.25);
        assert_eq!(y.fills, 2);
        let y = &years[1];
        assert_eq!(
            (y.year, y.first.as_str(), y.last.as_str()),
            (2025, "2025-01-06T09:00:00Z", "2025-01-07T09:00:00Z")
        );
        close(y.start_equity, 1100.0);
        close(y.total_return, 0.1);
        close(y.maximum_drawdown, 0.05);
        assert_eq!(y.fills, 3);

        assert_eq!(periods.len(), 1);
        assert_eq!(periods[0].peak, at("2024-12-26"));
        assert_eq!(periods[0].trough, at("2024-12-27"));
        assert_eq!(periods[0].recovery, Some(at("2025-01-07")));
        close(periods[0].depth, 0.25);
        assert_eq!(periods[0].days, 12);
    }
}
