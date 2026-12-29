//! The JPX part of the daily run (docs/spec/data.md §4.11): fetches 上場廃止銘柄一覧 and the
//! 指定履歴 once a day and stages their rows as `delisting_notices`, with a
//! `delisting_fetches` row for the day. The first run also reads the yearly pages of past
//! delistings and decisions; a Data Plane filled without the decisions takes them once with
//! `backfill_history` (a maintenance command, never the daily run). A page that cannot be fetched or read is its error code in the run's record;
//! it never stops the rest of the run.

use std::path::Path;

use qrp_data::{CalendarColumns, DataPlane, Date, Delisted, DelistingGate, Supervision};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fetch::Provider;

const LIST: &str = "listing/stocks/delisted/";
const HISTORY: &str = "listing/market-alerts/supervision/01.html";
/// The page of the year before the current one: a designation of that year is released on it
/// after the New Year (the JPX writes a release date on the row of the designation).
const HISTORY_PREVIOUS_YEAR: &str = "listing/market-alerts/supervision/01-archives-01.html";
/// The yearly pages `archives-01.html` (the year before) to `archives-NN.html`; fetched until
/// one is not there.
const ARCHIVES: u32 = 12;

/// The JPX part of a daily run.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct JpxRun {
    /// `OK`, `JPX_PARTIAL` (one page failed), or `JPX_FAILED` (both failed, the Data Plane
    /// could not be read or written, or the first run, which reads the yearly pages once, had a
    /// page fail in a way a later try can end and published nothing).
    pub outcome: String,
    /// The error code of each page that failed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<String>,
    /// The yearly pages of 上場廃止銘柄一覧 read (the first run, and the run that adds the past
    /// decisions).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub archives: usize,
    /// The yearly pages of 指定履歴 read (the decisions of the past years).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub history_archives: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// The sessions of the Data Plane's calendar, for the first session after a day.
struct Sessions(Vec<Date>);

impl Sessions {
    fn of(view: &qrp_data::View) -> Sessions {
        let mut sessions: Vec<Date> = Vec::new();
        for chunk in view.calendar(Date(i32::MIN), Date(i32::MAX)) {
            let columns = CalendarColumns::new(&chunk);
            sessions.extend(
                columns
                    .session_dates
                    .iter()
                    .zip(columns.division)
                    .filter(|(_, division)| matches!(**division, 1 | 2))
                    .map(|(day, _)| Date(*day)),
            );
        }
        Sessions(sessions)
    }

    fn next(&self, day: Date) -> Date {
        // The calendar is known from the first priced day on; before it, and past its end, the
        // next weekday.
        if self.0.first().is_some_and(|first| *first <= day) {
            let at = self.0.partition_point(|d| *d <= day);
            if let Some(next) = self.0.get(at) {
                return *next;
            }
        }
        let mut next = day.next();
        while matches!((next.0 + 3).rem_euclid(7), 5 | 6) {
            next = next.next();
        }
        next
    }
}

/// The yearly pages of 上場廃止銘柄一覧, from `archives-01.html` until one is not there or
/// cannot be read (that is the end of the pages, a failure in the record).
fn read_archives(provider: &Provider, failures: &mut Vec<String>) -> Vec<Vec<Delisted>> {
    let mut archives = Vec::new();
    for n in 1..=ARCHIVES {
        let path = format!("listing/stocks/delisted/archives-{n:02}.html");
        match read(provider, failures, &path, qrp_data::jpx_delisted) {
            Some(rows) => archives.push(rows),
            None => break,
        }
    }
    archives
}

/// The yearly pages of 指定履歴 (`01-archives-01.html`, the year before, ...), until the first
/// one that is not there (404). `None` when the set is not complete: no page at all, or a
/// page that failed otherwise (a partial set is never stored).
fn read_history_archives(
    provider: &Provider,
    failures: &mut Vec<String>,
) -> Option<Vec<Vec<Supervision>>> {
    let mut pages = Vec::new();
    for n in 1..=ARCHIVES {
        let path = format!("listing/market-alerts/supervision/01-archives-{n:02}.html");
        match read(provider, failures, &path, qrp_data::jpx_supervision) {
            Some(rows) => pages.push(rows),
            None => {
                let ended = failures.last().is_some_and(|f| f.ends_with("JPX_HTTP_404"));
                return (n > 1 && ended).then_some(pages);
            }
        }
    }
    Some(pages)
}

/// Stages the past decisions of `history_archives` and the delistings of `archives` (before
/// the current pages: a decision then states the delisting its list row would). `current` is
/// the list of the current year, which only gives a decision its delisting day.
fn stage_past(
    ingest: &mut qrp_data::Ingest,
    today: Date,
    archives: &[Vec<Delisted>],
    history_archives: &[Vec<Supervision>],
    current: &[Delisted],
    sessions: &Sessions,
) -> Result<()> {
    let next_session = |day: Date| sessions.next(day);
    if !history_archives.is_empty() {
        let lists: Vec<Delisted> = archives.iter().flatten().cloned().collect();
        let decisions: Vec<Supervision> = history_archives.iter().flatten().cloned().collect();
        ingest
            .add_delisting_history_archive(today, &lists, current, &decisions, &next_session)
            .map_err(|error| Error::Op(format!("stage the past decisions: {error}")))?;
    }
    for rows in archives {
        ingest
            .add_delisting_archive(today, rows, &next_session)
            .map_err(|error| Error::Op(format!("stage the delisting archive: {error}")))?;
    }
    Ok(())
}

/// Runs the JPX part for the JST day `today`.
pub fn run(data_root: &Path, provider: &Provider, today: Date) -> Result<JpxRun> {
    let plane = DataPlane::new(data_root);
    let view = plane
        .open_view()
        .map_err(|error| Error::Op(format!("open the Data Plane: {error}")))?;
    let first = view
        .delisting_fetches(Date(i32::MIN), Date(i32::MAX))
        .is_empty();
    let sessions = Sessions::of(&view);
    drop(view);
    let mut failures = Vec::new();
    let list: Option<Vec<Delisted>> = read(provider, &mut failures, LIST, qrp_data::jpx_delisted);
    let history: Option<Vec<Supervision>> =
        read(provider, &mut failures, HISTORY, qrp_data::jpx_supervision);
    // Every later run also reads the page of the year before, for the releases written there
    // (the first run reads all the yearly pages below).
    let previous_year: Option<Vec<Supervision>> = if first {
        None
    } else {
        read(
            provider,
            &mut failures,
            HISTORY_PREVIOUS_YEAR,
            qrp_data::jpx_supervision,
        )
    };
    // The first run only: the yearly pages of the past years (a Data Plane that was filled
    // before the past decisions were read takes them with `backfill_history`).
    let (archives, history_archives) = if first {
        (
            read_archives(provider, &mut failures),
            read_history_archives(provider, &mut failures).unwrap_or_default(),
        )
    } else {
        (Vec::new(), Vec::new())
    };
    // The yearly pages are read by the first run only (the Data Plane has no fetch yet), and a
    // set that is not complete is never stored. When a page of the first run failed in a way a
    // later try can end (a 5xx, no response), nothing is published, so that the try again is
    // the first run again and reads them.
    if first && failures.iter().any(|f| crate::daily::retryable_code(f)) {
        return Ok(JpxRun {
            outcome: "JPX_FAILED".to_owned(),
            failures,
            archives: 0,
            history_archives: 0,
        });
    }
    let mut ingest = plane
        .ingest()
        .map_err(|error| Error::Op(format!("open the ingest: {error}")))?;
    stage_past(
        &mut ingest,
        today,
        &archives,
        &history_archives,
        list.as_deref().unwrap_or_default(),
        &sessions,
    )?;
    if let Some(rows) = &previous_year {
        ingest.add_supervision_history(rows, &|day| sessions.next(day));
    }
    ingest
        .add_delisting(today, list.as_deref(), history.as_deref(), &|day| {
            sessions.next(day)
        })
        .map_err(|error| Error::Op(format!("stage the delisting notices: {error}")))?;
    ingest
        .publish()
        .map_err(|error| Error::Op(format!("publish the delisting notices: {error}")))?;
    let previous_failed = !first && previous_year.is_none();
    let outcome = match (list.is_some(), history.is_some()) {
        (true, true) if previous_failed => "JPX_PARTIAL",
        (true, true) => "OK",
        (false, false) => "JPX_FAILED",
        _ => "JPX_PARTIAL",
    };
    Ok(JpxRun {
        outcome: outcome.to_owned(),
        failures,
        archives: archives.len(),
        history_archives: history_archives.len(),
    })
}

/// What `backfill_history` did.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Backfill {
    /// The Data Plane already has decisions dated before this year: nothing was read.
    Done,
    /// The past decisions were read and stored.
    Added {
        /// The yearly pages of 指定履歴 and of 上場廃止銘柄一覧 read.
        history_pages: usize,
        list_pages: usize,
        /// The 「上場廃止の決定」 rows on the pages.
        decisions: usize,
        /// Pages that could not be read (the end of the yearly pages is one).
        failures: Vec<String>,
    },
}

/// Adds the decisions of the past years to a Data Plane that was filled from the current page
/// only (docs/spec/data.md §4.11): reads the yearly pages of 指定履歴 and 上場廃止銘柄一覧 and the
/// current list, and stages the decisions beside the rows the Data Plane has. A one-time
/// maintenance, not a part of the daily run. Does nothing when the Data Plane has a decision
/// dated before this year. Nothing is stored unless every page of 指定履歴 was read.
pub fn backfill_history(data_root: &Path, provider: &Provider, today: Date) -> Result<Backfill> {
    let plane = DataPlane::new(data_root);
    let view = plane
        .open_view()
        .map_err(|error| Error::Op(format!("open the Data Plane: {error}")))?;
    let year_start = Date::parse(&format!("{}-01-01", &today.to_string()[..4]))
        .ok_or_else(|| Error::Op("the year of today".to_owned()))?;
    let ids: Vec<&str> = view.instrument_ids().collect();
    let gate = DelistingGate::new(&view, &ids);
    let done = (0..ids.len()).any(|lane| {
        gate.notices(lane)
            .iter()
            .any(|n| n.announced_on.is_some_and(|d| d < year_start.0))
    });
    if done {
        return Ok(Backfill::Done);
    }
    let sessions = Sessions::of(&view);
    drop(gate);
    drop(ids);
    drop(view);
    let mut failures = Vec::new();
    let current = read(provider, &mut failures, LIST, qrp_data::jpx_delisted)
        .ok_or_else(|| Error::Op(format!("read the current list: {}", failures.join(", "))))?;
    let archives = read_archives(provider, &mut failures);
    let Some(history_archives) = read_history_archives(provider, &mut failures) else {
        return Err(Error::Op(format!(
            "the yearly pages of 指定履歴 were not all read; nothing stored ({})",
            failures.join(", ")
        )));
    };
    let decisions = history_archives
        .iter()
        .flatten()
        .filter(|row| row.designation == qrp_data::Designation::DelistingDecided)
        .count();
    let mut ingest = plane
        .ingest()
        .map_err(|error| Error::Op(format!("open the ingest: {error}")))?;
    stage_past(
        &mut ingest,
        today,
        &archives,
        &history_archives,
        &current,
        &sessions,
    )?;
    ingest
        .publish()
        .map_err(|error| Error::Op(format!("publish the past decisions: {error}")))?;
    Ok(Backfill::Added {
        history_pages: history_archives.len(),
        list_pages: archives.len(),
        decisions,
        failures,
    })
}

/// What `backfill_supervision` did.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SupervisionBackfill {
    /// The yearly pages of 指定履歴 read, and the rows of 監理銘柄（確認中・審査中）on them and
    /// on the current page.
    pub history_pages: usize,
    pub designations: usize,
    /// The events stored now; the events the Data Plane had are not stated again (so a second
    /// run stores none).
    pub events: usize,
    /// Pages that could not be read (the end of the yearly pages is one).
    pub failures: Vec<String>,
}

/// Adds the 監理銘柄 events of the past years (docs/spec/data.md §4.11) to the Data Plane:
/// reads the yearly pages of 指定履歴 and the current page and stages their 監理銘柄 rows as
/// `supervision_events`, beside the rows the Data Plane has (only added; no other relation is
/// touched, no fetch is recorded). Nothing is stored unless every yearly page and the current
/// page was read. Safe to run again.
pub fn backfill_supervision(data_root: &Path, provider: &Provider) -> Result<SupervisionBackfill> {
    let plane = DataPlane::new(data_root);
    let view = plane
        .open_view()
        .map_err(|error| Error::Op(format!("open the Data Plane: {error}")))?;
    let sessions = Sessions::of(&view);
    drop(view);
    let mut failures = Vec::new();
    let Some(archives) = read_history_archives(provider, &mut failures) else {
        return Err(Error::Op(format!(
            "the yearly pages of 指定履歴 were not all read; nothing stored ({})",
            failures.join(", ")
        )));
    };
    let current =
        read(provider, &mut failures, HISTORY, qrp_data::jpx_supervision).ok_or_else(|| {
            Error::Op(format!(
                "read the current page of 指定履歴; nothing stored ({})",
                failures.join(", ")
            ))
        })?;
    let rows: Vec<Supervision> = archives.iter().flatten().chain(&current).cloned().collect();
    let designations = rows
        .iter()
        .filter(|row| row.designation != qrp_data::Designation::DelistingDecided)
        .count();
    let mut ingest = plane
        .ingest()
        .map_err(|error| Error::Op(format!("open the ingest: {error}")))?;
    let events = ingest.add_supervision_history(&rows, &|day| sessions.next(day));
    ingest
        .publish()
        .map_err(|error| Error::Op(format!("publish the supervision events: {error}")))?;
    Ok(SupervisionBackfill {
        history_pages: archives.len(),
        designations,
        events,
        failures,
    })
}

/// The rows of the page at `path`, or `None` with what went wrong kept in `failures`.
fn read<T>(
    provider: &Provider,
    failures: &mut Vec<String>,
    path: &str,
    parse: fn(&[u8]) -> Result<Vec<T>, qrp_data::Rejection>,
) -> Option<Vec<T>> {
    match provider.jpx_page(path) {
        Err(code) => {
            failures.push(format!("{path}: {code}"));
            None
        }
        Ok(body) => match parse(&body) {
            Ok(rows) => Some(rows),
            Err(rejection) => {
                failures.push(format!("{path}: {}", rejection.code()));
                None
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use qrp_data::DelistingColumns;
    use serde_json::json;

    use super::*;
    use crate::mock::Mock;

    fn day(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!(
            "{}/../qrp-data/tests/fixtures/jpx/{name}.html",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    /// A Data Plane with a calendar of weekdays from 2026-10-26 to 2026-12-04 and a price row
    /// on 2026-10-30 for the instruments of the pages' first rows.
    fn plane(root: &Path) {
        let plane = DataPlane::new(root);
        let mut ingest = plane.ingest().unwrap();
        let (first, last) = (day("2026-10-26"), day("2026-12-04"));
        let mut rows = Vec::new();
        let mut d = first;
        while d <= last {
            let weekday = !matches!((d.0 + 3).rem_euclid(7), 5 | 6);
            rows.push(json!({"Date": d.to_string(), "HolDiv": if weekday { "1" } else { "0" }}));
            d = d.next();
        }
        ingest
            .add_calendar(json!({"data": rows}).to_string().as_bytes(), first, last)
            .unwrap();
        let bars: Vec<_> = ["Z0160", "Z0110", "Z0010", "Z0020"]
            .iter()
            .map(|code| {
                json!({"Date": "2026-10-30", "Code": code, "O": 1.0, "H": 1.0, "L": 1.0, "C": 1.0,
                       "Vo": 1.0, "AdjFactor": 1.0})
            })
            .collect();
        ingest
            .add_daily_bars(json!({"data": bars}).to_string().as_bytes())
            .unwrap();
        ingest.publish().unwrap();
    }

    fn notices(root: &Path, id: &str) -> Vec<(Date, Option<Date>, Option<Date>)> {
        let view = DataPlane::new(root).open_view().unwrap();
        let mut out = Vec::new();
        for chunks in view
            .delisting_notices(&[id], Date(i32::MIN), Date(i32::MAX))
            .to_vecs()
        {
            for chunk in &chunks {
                let c = DelistingColumns::new(chunk);
                for i in 0..chunk.len() {
                    out.push((
                        Date(c.usable_from[i]),
                        c.delisting_date(i).map(Date),
                        c.announced_on(i).map(Date),
                    ));
                }
            }
        }
        out
    }

    #[test]
    fn the_first_run_reads_the_yearly_pages_and_every_run_the_two_pages() {
        let dir = tempfile::tempdir().unwrap();
        plane(dir.path());
        let ok = |name: &str| (200, fixture(name));
        let routes: HashMap<String, Vec<(u16, String)>> = HashMap::from([
            ("listing/stocks/delisted/?".into(), vec![ok("delisted_now")]),
            (
                "listing/market-alerts/supervision/01.html?".into(),
                vec![ok("supervision_01")],
            ),
            (
                "listing/stocks/delisted/archives-01.html?".into(),
                vec![ok("delisted_archive_01")],
            ),
            (
                "listing/market-alerts/supervision/01-archives-01.html?".into(),
                vec![ok("supervision_archive_01")],
            ),
        ]);
        let mock = Mock::start(routes);
        let provider = Provider::jpx_at(&mock.base);
        let run = run(dir.path(), &provider, day("2026-10-30")).unwrap();
        // archives-02 is not there: the yearly pages end, which is no failure.
        assert_eq!(run.outcome, "OK");
        assert_eq!((run.archives, run.history_archives), (1, 1));
        assert_eq!(
            run.failures,
            vec![
                "listing/stocks/delisted/archives-02.html: JPX_HTTP_404",
                "listing/market-alerts/supervision/01-archives-02.html: JPX_HTTP_404"
            ]
        );
        // 架空・彩: decided 2026-10-30, usable from the next session; delisted 2026-12-01.
        assert_eq!(
            notices(dir.path(), "JP_Z016"),
            vec![(
                day("2026-11-02"),
                Some(day("2026-12-01")),
                Some(day("2026-10-30"))
            )]
        );
        // 架空出版: decided 10-28 (usable from 10-29); its delisting is on the list once.
        assert_eq!(
            notices(dir.path(), "JP_Z011"),
            vec![(
                day("2026-10-29"),
                Some(day("2027-04-01")),
                Some(day("2026-10-28"))
            )]
        );
        // 架空工業: decided 2025-12-01 (the past page of 指定履歴), delisted 2025-12-29 as the
        // yearly list says; one row, usable from the decision's next session.
        assert_eq!(
            notices(dir.path(), "JP_Z001"),
            vec![(
                day("2025-12-02"),
                Some(day("2025-12-29")),
                Some(day("2025-12-01"))
            )]
        );
        // The next day: the two pages and the page of the year before (no other yearly page is
        // asked), nothing new.
        let before = mock.requests().len();
        let again = super::run(dir.path(), &provider, day("2026-10-31")).unwrap();
        assert_eq!((again.outcome.as_str(), again.archives), ("OK", 0));
        assert_eq!(mock.requests().len() - before, 3);
        assert_eq!(notices(dir.path(), "JP_Z016").len(), 1);
    }

    #[test]
    fn a_first_run_with_a_yearly_page_that_failed_publishes_nothing_so_the_retry_reads_them() {
        let dir = tempfile::tempdir().unwrap();
        plane(dir.path());
        let ok = |name: &str| (200, fixture(name));
        let routes: HashMap<String, Vec<(u16, String)>> = HashMap::from([
            ("listing/stocks/delisted/?".into(), vec![ok("delisted_now")]),
            (
                "listing/market-alerts/supervision/01.html?".into(),
                vec![ok("supervision_01")],
            ),
            // The first answer of a yearly page is a 503; the retry gets the page.
            (
                "listing/stocks/delisted/archives-01.html?".into(),
                vec![(503, "busy".to_owned()), ok("delisted_archive_01")],
            ),
            (
                "listing/market-alerts/supervision/01-archives-01.html?".into(),
                vec![ok("supervision_archive_01")],
            ),
        ]);
        let mock = Mock::start(routes);
        let provider = Provider::jpx_at(&mock.base);
        let first = run(dir.path(), &provider, day("2026-10-30")).unwrap();
        assert_eq!(first.outcome, "JPX_FAILED");
        assert!(
            first
                .failures
                .iter()
                .any(|f| f == "listing/stocks/delisted/archives-01.html: JPX_HTTP_503")
        );
        let view = DataPlane::new(dir.path()).open_view().unwrap();
        assert!(
            view.delisting_fetches(Date(i32::MIN), Date(i32::MAX))
                .is_empty(),
            "nothing was published"
        );
        drop(view);
        // The retry is the first run: it reads the yearly pages and stores the past decisions.
        let again = run(dir.path(), &provider, day("2026-10-30")).unwrap();
        assert_eq!(again.outcome, "OK");
        assert_eq!((again.archives, again.history_archives), (1, 1));
        assert_eq!(notices(dir.path(), "JP_Z001").len(), 1);
    }

    #[test]
    fn the_past_decisions_are_added_once_by_the_maintenance_and_never_by_the_daily_run() {
        let dir = tempfile::tempdir().unwrap();
        plane(dir.path());
        let ok = |name: &str| (200, fixture(name));
        let mock = |extra: Option<(&str, &str)>| {
            let mut routes: HashMap<String, Vec<(u16, String)>> = HashMap::from([
                ("listing/stocks/delisted/?".into(), vec![ok("delisted_now")]),
                (
                    "listing/market-alerts/supervision/01.html?".into(),
                    vec![ok("supervision_01")],
                ),
                (
                    "listing/stocks/delisted/archives-01.html?".into(),
                    vec![ok("delisted_archive_01")],
                ),
            ]);
            if let Some((path, name)) = extra {
                routes.insert(path.into(), vec![ok(name)]);
            }
            Mock::start(routes)
        };
        // A Data Plane filled when the yearly page of 指定履歴 was not there: it has the
        // delisting, without its decision.
        let without = mock(None);
        let first = run(
            dir.path(),
            &Provider::jpx_at(&without.base),
            day("2026-10-30"),
        )
        .unwrap();
        assert_eq!(first.history_archives, 0);
        assert_eq!(
            notices(dir.path(), "JP_Z001"),
            vec![(day("2025-12-29"), Some(day("2025-12-29")), None)]
        );
        // The daily run of the next day does not look for it, though the page is there now.
        let with = mock(Some((
            "listing/market-alerts/supervision/01-archives-01.html?",
            "supervision_archive_01",
        )));
        let provider = Provider::jpx_at(&with.base);
        let daily = super::run(dir.path(), &provider, day("2026-10-31")).unwrap();
        assert_eq!((daily.archives, daily.history_archives), (0, 0));
        // The two pages and the page of the year before; no list of delistings of a year.
        assert_eq!(with.requests().len(), 3);
        // The maintenance adds the decision beside the row the Data Plane had.
        let done = backfill_history(dir.path(), &provider, day("2026-11-02")).unwrap();
        let Backfill::Added {
            history_pages,
            list_pages,
            decisions,
            ..
        } = done
        else {
            panic!("the decisions were not added: {done:?}");
        };
        assert_eq!((history_pages, list_pages, decisions), (1, 1, 1));
        let mut rows = notices(dir.path(), "JP_Z001");
        rows.sort();
        assert_eq!(
            rows,
            vec![
                (
                    day("2025-12-02"),
                    Some(day("2025-12-29")),
                    Some(day("2025-12-01"))
                ),
                (day("2025-12-29"), Some(day("2025-12-29")), None),
            ]
        );
        // Run again: nothing is read.
        let before = with.requests().len();
        assert_eq!(
            backfill_history(dir.path(), &provider, day("2026-11-03")).unwrap(),
            Backfill::Done
        );
        assert_eq!(with.requests().len(), before);
        assert_eq!(notices(dir.path(), "JP_Z001").len(), 2);
    }

    /// `(usable_from, event)` of the supervision events of `id`.
    fn events(root: &Path, id: &str) -> Vec<(Date, u8)> {
        let view = DataPlane::new(root).open_view().unwrap();
        qrp_data::SupervisionGate::new(&view, &[id])
            .events(0)
            .iter()
            .map(|e| (Date(e.usable_from), e.event))
            .collect()
    }

    /// A page of 指定履歴 with one designation of 架空工業 (Z001) on 2026-10-20 whose release date
    /// is `released` (`-` when it is not written).
    fn page_of_a_designation(released: &str) -> String {
        format!(
            "<html><body><table class=\"fixedhead\"><thead><tr><th>指定年月日</th><th>銘柄名</th>\
             <th>コード</th><th>市場区分<sup>（注）</sup></th><th>解除年月日</th><th>内容</th>\
             <th>備考</th></tr></thead><tbody><tr><td>2026/10/20</td><td>架空工業（株）</td>\
             <td>Z001</td><td>スタンダード</td><td>{released}</td><td><div><p>監理銘柄（確認中）指定</p>\
             </div></td><td></td></tr></tbody></table></body></html>"
        )
    }

    #[test]
    fn a_release_written_later_on_the_page_of_the_year_before_is_stored_by_the_daily_run() {
        let dir = tempfile::tempdir().unwrap();
        plane(dir.path());
        let ok = |name: &str| (200, fixture(name));
        let mock = Mock::start(HashMap::from([
            (
                "listing/stocks/delisted/?".to_owned(),
                vec![ok("delisted_now")],
            ),
            (
                "listing/market-alerts/supervision/01.html?".to_owned(),
                vec![ok("supervision_01")],
            ),
            (
                "listing/stocks/delisted/archives-01.html?".to_owned(),
                vec![ok("delisted_archive_01")],
            ),
            // The answers of the yearly page in turn: the designation without a release, then
            // with the release the JPX wrote later.
            (
                "listing/market-alerts/supervision/01-archives-01.html?".to_owned(),
                vec![
                    (200, page_of_a_designation("-")),
                    (200, page_of_a_designation("2026/10/28")),
                ],
            ),
        ]));
        let provider = Provider::jpx_at(&mock.base);
        // The first run reads the yearly page: the designation is in force.
        run(dir.path(), &provider, day("2026-10-30")).unwrap();
        assert_eq!(
            events(dir.path(), "JP_Z001"),
            vec![(day("2026-10-21"), qrp_data::EVENT_CONFIRMING)]
        );
        // The next day's run reads the page of the year before again and stores the release.
        let again = super::run(dir.path(), &provider, day("2026-10-31")).unwrap();
        assert_eq!(again.outcome, "OK");
        assert_eq!(
            events(dir.path(), "JP_Z001"),
            vec![
                (day("2026-10-21"), qrp_data::EVENT_CONFIRMING),
                (day("2026-10-29"), qrp_data::EVENT_RELEASED),
            ]
        );
        // A run that finds nothing new stores nothing more.
        super::run(dir.path(), &provider, day("2026-11-02")).unwrap();
        assert_eq!(events(dir.path(), "JP_Z001").len(), 2);
    }

    #[test]
    fn the_supervision_maintenance_stores_the_events_once_and_nothing_when_a_page_fails() {
        let dir = tempfile::tempdir().unwrap();
        plane(dir.path());
        let ok = |name: &str| (200, fixture(name));
        let routes = |archive: (u16, String)| {
            Mock::start(HashMap::from([
                (
                    "listing/market-alerts/supervision/01.html?".to_owned(),
                    vec![ok("supervision_01")],
                ),
                (
                    "listing/market-alerts/supervision/01-archives-01.html?".to_owned(),
                    vec![archive],
                ),
            ]))
        };
        // A yearly page that fails: nothing is stored.
        let failing = routes((503, String::new()));
        let result = backfill_supervision(dir.path(), &Provider::jpx_at(&failing.base));
        assert!(result.is_err());
        assert!(events(dir.path(), "JP_Z011").is_empty());
        // All pages read: the events are stored, and a second run stores none.
        let mock = routes(ok("supervision_archive_01"));
        let provider = Provider::jpx_at(&mock.base);
        let done = backfill_supervision(dir.path(), &provider).unwrap();
        assert_eq!(done.history_pages, 1);
        assert!(done.designations > 0, "{done:?}");
        assert!(done.events > 0, "{done:?}");
        let stored = events(dir.path(), "JP_Z011");
        let again = backfill_supervision(dir.path(), &provider).unwrap();
        assert_eq!(again.events, 0);
        assert_eq!(events(dir.path(), "JP_Z011"), stored);
        // No delisting notice and no fetch is written by it.
        assert!(notices(dir.path(), "JP_Z011").is_empty());
    }

    #[test]
    fn the_maintenance_stores_nothing_when_a_yearly_page_of_the_history_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        plane(dir.path());
        let mock = Mock::start(HashMap::from([
            (
                "listing/stocks/delisted/?".to_owned(),
                vec![(200, fixture("delisted_now"))],
            ),
            (
                "listing/market-alerts/supervision/01-archives-01.html?".to_owned(),
                vec![(200, fixture("supervision_archive_01"))],
            ),
            (
                "listing/market-alerts/supervision/01-archives-02.html?".to_owned(),
                vec![(503, String::new())],
            ),
        ]));
        let provider = Provider::jpx_at(&mock.base);
        assert!(backfill_history(dir.path(), &provider, day("2026-11-02")).is_err());
        assert!(notices(dir.path(), "JP_Z001").is_empty());
    }

    #[test]
    fn a_page_that_cannot_be_read_is_a_failure_of_the_run_and_the_other_page_still_counts() {
        let dir = tempfile::tempdir().unwrap();
        plane(dir.path());
        let mock = Mock::start(HashMap::from([
            (
                "listing/stocks/delisted/?".to_owned(),
                vec![(200, "<html>changed</html>".to_owned())],
            ),
            (
                "listing/market-alerts/supervision/01.html?".to_owned(),
                vec![(200, fixture("supervision_01"))],
            ),
        ]));
        let run = run(dir.path(), &Provider::jpx_at(&mock.base), day("2026-10-30")).unwrap();
        assert_eq!(run.outcome, "JPX_PARTIAL");
        assert_eq!(
            run.failures[0],
            "listing/stocks/delisted/: JPX_INVALID_PAGE"
        );
        // The decision is stored without the delisting day the list would have given.
        assert_eq!(
            notices(dir.path(), "JP_Z016"),
            vec![(day("2026-11-02"), None, Some(day("2026-10-30")))]
        );
        let view = DataPlane::new(dir.path()).open_view().unwrap();
        assert_eq!(
            view.delisting_fetches(day("2026-10-01"), day("2026-12-31")),
            vec![(day("2026-10-30"), None, Some(12))]
        );
    }
}
