//! The daily fetch (docs/spec/data.md §1): while it is enabled, once per JST day at or after
//! 19:00 the Service checks the J-Quants subscription's latest day and queues a fetch from
//! the day after the fetched day (the last session with a price row) to that latest day.
//! The same run first checks the latest day of the 日本銀行 USD/JPY rate and queues its fetch
//! from the day after the last fetched day (when nothing is fetched yet, from
//! [`BOJ_HISTORY_DAYS`] before the daily fetch's first day). That task is queued before the
//! J-Quants one, and the day's compute ([`crate::compute`]) waits for both.
//!
//! A day passes without a run while a J-Quants task is `QUEUED` or `RUNNING`; the run happens
//! once that task has ended. A failed check is recorded as the day's run; one that a later
//! try can end (a 5xx, no response) is tried again after 1, 5, 15, then every 30 minutes
//! ([`RETRY_BACKOFF`]) until 03:00 JST of the day after, any other is tried again the next
//! day. Days that a fetch could not publish stay after the fetched day, so the next
//! run fetches them again.
//!
//! The hour is a setting (`daily.json` `hour_jst`, [`HOUR_JST`] when absent), and a run does
//! not depend on the Service having been up at that hour (docs/spec/data.md §1.1):
//! - A slot (the JST day whose hour the clock has passed) whose run has not happened is run
//!   as soon as the Service ticks, e.g. after the Mac wakes in the morning.
//! - When the check finds the subscription one session behind the day that should be
//!   published by now ([`expected_day`]), the run is `NOT_PUBLISHED` and is checked again
//!   every [`RETRY_EVERY`] seconds until 03:00 JST of the day after ([`window_end`]).
//! - The first tick of a Service, and the first after a long gap (the machine slept), also
//!   runs when the fetched day is behind the expected day, unless the last run was less than
//!   [`RETRY_EVERY`] ago (a holiday: every opened lid would check again). That run is the
//!   check alone; the 日本銀行 and JPX parts belong to the slot's first run.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use qrp_data::{DataPlane, Date};

use crate::clock;
use crate::error::{Error, Result};
use crate::fetch::{self, Provider, Providers};
use crate::queue::{Origin, Queue, Source};
use crate::setup::{self, BojRun, DailyRun};

/// The JST hour from which the day's run is due.
pub const HOUR_JST: u32 = 19;
/// The 日本銀行 part's outcome when reading the Data Plane or the Queue failed (the error
/// itself goes to the Service log).
pub const BOJ_DAILY_FAILED: &str = "BOJ_DAILY_FAILED";
/// The JPX part's outcome when reading or writing the Data Plane failed.
pub const JPX_DAILY_FAILED: &str = "JPX_DAILY_FAILED";
/// The days before the daily fetch's first day that the first 日本銀行 fetch starts at, so
/// that the first sessions have the rate of the days before them (dsl.md §3).
pub const BOJ_HISTORY_DAYS: i32 = 31;
/// The outcome of a run that found the subscription one session behind the expected day.
pub const NOT_PUBLISHED: &str = "NOT_PUBLISHED";
/// How long after a `NOT_PUBLISHED` run the check is made again, in seconds.
pub const RETRY_EVERY: i64 = 30 * 60;
/// The waits between the tries of a part that failed in a way a later try can end (a 5xx, no
/// response), in seconds: the wait after the first failure, the second, and so on; the last
/// repeats until the end of the retries (03:00 JST of the day after the run's day).
pub const RETRY_BACKOFF: [i64; 4] = [60, 5 * 60, 15 * 60, 30 * 60];
/// How often the scheduler looks at the clock.
const TICK: Duration = Duration::from_secs(30);
/// A gap between two ticks longer than this means the machine slept; seconds.
const WAKE_GAP: i64 = 300;

/// The JST hour from which the day's run is due under `daily`'s setting.
pub fn hour_of(daily: &setup::Daily) -> u32 {
    daily.hour_jst.filter(|hour| *hour < 24).unwrap_or(HOUR_JST)
}

/// The latest session day that should be published at `now` when the day's run is due from
/// `hour_at`: today once the hour has passed, else the day before, and the Friday before when
/// that is a weekend. Holidays are not known (the calendar of a day that is not yet fetched
/// is not in the Data Plane), so on a holiday this is a day without a session.
pub fn expected_day(now: i64, hour_at: u32) -> Date {
    let (day, hour) = clock::jst_day_hour(now);
    let mut expected = if hour >= hour_at {
        day
    } else {
        Date(day.0 - 1)
    };
    // 1970-01-01 was a Thursday.
    while matches!((expected.0 + 3).rem_euclid(7), 5 | 6) {
        expected = Date(expected.0 - 1);
    }
    expected
}

/// The last weekday before `day`.
fn weekday_before(day: Date) -> Date {
    let mut before = Date(day.0 - 1);
    while matches!((before.0 + 3).rem_euclid(7), 5 | 6) {
        before = Date(before.0 - 1);
    }
    before
}

/// The end of the time in which a run is checked again (`NOT_PUBLISHED`, or a part that failed
/// in a way a later try can end): 03:00 JST of the day after `day`, the JST day the run is
/// for.
fn window_end(day: Date) -> i64 {
    (i64::from(day.0) + 1) * 86_400 - 6 * 3600
}

/// Whether the failure code of a connection check or of one JPX page ("<page>: <code>") is
/// one a later try can end: a 5xx or no response. A 429 is not: the request was already sent
/// again after waits ([`crate::queue::retryable`] counts it for a task).
pub fn retryable_code(code: &str) -> bool {
    let code = code.rsplit(": ").next().unwrap_or(code);
    !code.ends_with("_HTTP_429") && crate::queue::retryable(code)
}

/// Whether the 日本銀行 part of `run` failed in a way a later try can end.
fn boj_retryable(run: &DailyRun) -> bool {
    run.boj
        .as_ref()
        .is_some_and(|boj| retryable_code(&boj.outcome))
}

/// Whether a page of the JPX part of `run` failed in a way a later try can end.
fn jpx_retryable(run: &DailyRun) -> bool {
    run.jpx
        .as_ref()
        .is_some_and(|jpx| jpx.failures.iter().any(|failure| retryable_code(failure)))
}

/// Whether the run of the slot the clock is in has not happened: from `hour_at` the run of
/// `day` itself (never run before: it waits for the first hour); before it, the run of the
/// day before, when the Service has run before and missed that evening.
fn slot_unrun(last: Option<&DailyRun>, day: Date, hour: u32, hour_at: u32) -> bool {
    if hour >= hour_at {
        last.is_none_or(|run| run.day < day)
    } else {
        last.is_some_and(|run| run.day.0 < day.0 - 1)
    }
}

/// Starts the scheduler thread of the daily fetch.
pub fn spawn(data_root: PathBuf, providers: Arc<Providers>) {
    thread::spawn(move || {
        // The first tick of a Service, and the first after the machine slept, catch up.
        let mut before: Option<i64> = None;
        loop {
            let now = clock::now_secs();
            let catch_up = before.is_none_or(|before| now - before > WAKE_GAP);
            before = Some(now);
            if let Err(error) = tick_with(&data_root, &providers, now, catch_up) {
                eprintln!("qrp daily: {error}");
            }
            thread::sleep(TICK);
        }
    });
}

/// Runs the daily fetch when it is due at `now` (seconds since the epoch). Returns the run it
/// recorded, if any.
#[cfg(test)]
pub fn tick(data_root: &Path, providers: &Providers, now: i64) -> Result<Option<DailyRun>> {
    tick_with(data_root, providers, now, false)
}

/// [`tick`]; `catch_up` is whether this is the first tick of a Service or after a gap.
pub fn tick_with(
    data_root: &Path,
    providers: &Providers,
    now: i64,
    catch_up: bool,
) -> Result<Option<DailyRun>> {
    let daily = setup::daily(data_root)?;
    if !daily.enabled {
        return Ok(None);
    }
    // A failed task of the daily fetch whose retry time has come is queued again, whatever the
    // slot (the retry waits are minutes, and the slot's run is already recorded).
    for task in Queue::new(data_root).retry_due(now)? {
        eprintln!(
            "{}",
            serde_json::json!({
                "event": "daily_retry", "id": task.id, "source": task.source,
                "from": task.from, "to": task.to, "attempt": task.attempt,
            })
        );
    }
    let (today, hour) = clock::jst_day_hour(now);
    let hour_at = hour_of(&daily);
    let expected = expected_day(now, hour_at);
    let last = daily.last_run.as_ref();
    let slot_unrun = slot_unrun(last, today, hour, hour_at);
    let retry = last.is_some_and(|run| {
        run.retry_at
            .is_some_and(|at| now >= at && now < window_end(run.day))
    });
    let checked_lately = last
        .and_then(|run| clock::parse_utc_timestamp(&run.at))
        .is_some_and(|at| now - at < RETRY_EVERY);
    let behind = catch_up
        && !checked_lately
        && fetched_day(data_root)
            .ok()
            .flatten()
            .is_some_and(|fetched| fetched < expected);
    if !(slot_unrun || retry || behind) {
        return Ok(None);
    }
    let queue = Queue::new(data_root);
    if queue.active(Source::Jquants)? || queue.retry_pending(Source::Jquants)? {
        return Ok(None);
    }
    // The JST day whose hour the clock has passed: what the run is recorded for.
    let day = if hour >= hour_at {
        today
    } else {
        Date(today.0 - 1)
    };
    // A retry or a catch-up checks the subscription again; the other parts belong to the run
    // of the slot, and are done again only when they failed in a way a later try can end and
    // the retries of the run are not over (a catch-up after 03:00 does not add one).
    let before = last.filter(|run| !slot_unrun && run.boj.is_some() && run.jpx.is_some());
    let in_window = |run: &DailyRun| now < window_end(run.day);
    let boj = match before.filter(|run| !(in_window(run) && boj_retryable(run))) {
        Some(run) => run.boj.clone().unwrap(),
        // A 日本銀行 failure is its part of the run, so the J-Quants part is still recorded.
        None => boj(data_root, &providers.boj, &queue, &daily, today).unwrap_or_else(|error| {
            eprintln!("qrp daily: BOJ: {error}");
            BojRun {
                outcome: BOJ_DAILY_FAILED.to_owned(),
                task: None,
            }
        }),
    };
    let jpx = match before.filter(|run| !(in_window(run) && jpx_retryable(run))) {
        Some(run) => run.jpx.clone().unwrap(),
        // The JPX part never stops the rest of the run either.
        None => crate::delisting::run(data_root, &providers.jpx, today).unwrap_or_else(|error| {
            eprintln!("qrp daily: JPX: {error}");
            crate::delisting::JpxRun {
                outcome: JPX_DAILY_FAILED.to_owned(),
                failures: Vec::new(),
                archives: 0,
                history_archives: 0,
            }
        }),
    };
    // The runs of this slot so far: where the wait between the tries of a failed part is on its
    // ladder.
    let retries = last
        .filter(|run| run.day == day)
        .map_or(0, |run| run.retries + 1);
    let run = |outcome: &str, task| DailyRun {
        day,
        at: clock::utc_timestamp(now),
        outcome: outcome.to_owned(),
        task,
        retry_at: None,
        retries,
        boj: Some(boj.clone()),
        jpx: Some(jpx.clone()),
    };
    let run = match fetch::check_jquants(data_root, &providers.jquants) {
        Err(code) => run(&code, None),
        Ok((_, latest)) => {
            let from = match fetched_day(data_root)? {
                Some(fetched) => fetched.next(),
                None => daily
                    .start
                    .ok_or_else(|| Error::Op("daily.json has no start".into()))?,
            };
            if from > latest {
                // One session behind the day that should be published by now: wait for it.
                // Further behind is a plan that lags (Free) or an outage, as before.
                if latest < expected && latest >= weekday_before(expected) {
                    let again = now + RETRY_EVERY;
                    DailyRun {
                        retry_at: (again < window_end(day)).then_some(again),
                        ..run(NOT_PUBLISHED, None)
                    }
                } else {
                    run("UP_TO_DATE", None)
                }
            } else {
                let task = queue.enqueue(Source::Jquants, from, latest, Origin::Daily)?;
                run("QUEUED", Some(task.id))
            }
        }
    };
    // A part that failed in a way a later try can end (the connection check of J-Quants, 日本銀行,
    // a JPX page: a 5xx, no response) is tried again after 1, 5, 15, then every 30 minutes, until
    // 03:00 JST of the day after the run's day ([`RETRY_BACKOFF`]).
    // A `NOT_PUBLISHED` run's own wait (30 minutes) gives way to the shorter one of a failed
    // part: the ladder is not stretched by a day's data that is not out yet.
    let mut run = run;
    if retryable_code(&run.outcome) || boj_retryable(&run) || jpx_retryable(&run) {
        let wait = RETRY_BACKOFF[(run.retries as usize).min(RETRY_BACKOFF.len() - 1)];
        let again = now + wait;
        if again < window_end(day) {
            run.retry_at = Some(run.retry_at.map_or(again, |at| at.min(again)));
        }
    }
    // Only the run is recorded: the check took a while, and the screen may have changed the
    // rest (disabled the daily fetch, confirmed a plan) meanwhile.
    setup::update_daily(data_root, |daily| daily.last_run = Some(run.clone()))?;
    Ok(Some(run))
}

/// The 日本銀行 part of the day's run. A failed check is its error code; an error reading the
/// Data Plane or the Queue is returned (the caller records [`BOJ_DAILY_FAILED`]). A task
/// still `QUEUED` or `RUNNING` is left to finish (`BOJ_TASK_ACTIVE`); the next day's run
/// fetches what it did not.
fn boj(
    data_root: &Path,
    provider: &Provider,
    queue: &Queue,
    daily: &setup::Daily,
    today: Date,
) -> Result<BojRun> {
    let run = |outcome: &str, task| BojRun {
        outcome: outcome.to_owned(),
        task,
    };
    if queue.active(Source::Boj)? || queue.retry_pending(Source::Boj)? {
        return Ok(run("BOJ_TASK_ACTIVE", None));
    }
    let from = match fetched_fx_day(data_root)? {
        Some(fetched) => fetched.next(),
        None => {
            let start = daily
                .start
                .ok_or_else(|| Error::Op("daily.json has no start".into()))?;
            Date(start.0 - BOJ_HISTORY_DAYS)
        }
    };
    Ok(match fetch::check_boj(provider, today) {
        Err(code) => run(&code, None),
        Ok(latest) if from > latest => run("UP_TO_DATE", None),
        Ok(latest) => {
            let task = queue.enqueue(Source::Boj, from, latest, Origin::Daily)?;
            run("QUEUED", Some(task.id))
        }
    })
}

/// When the daily fetch runs next, as of `now` (seconds since the epoch).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NextRun {
    /// At the hour ([`hour_of`]) on that JST day.
    At(Date),
    /// Now: the day's run is due since the hour on that JST day and has not happened yet
    /// (the Service is stopped, or waits for a J-Quants task to end).
    Due(Date),
    /// The check again of a `NOT_PUBLISHED` run, or of one with a part that failed in a way a
    /// later try can end, at that time (seconds since the epoch).
    Retry(i64),
}

/// When the enabled daily fetch runs next: today's run unless it already happened, else
/// tomorrow's.
pub fn next_run(daily: &setup::Daily, now: i64) -> NextRun {
    let (day, hour) = clock::jst_day_hour(now);
    let hour_at = hour_of(daily);
    let last = daily.last_run.as_ref();
    if let Some((at, run_day)) = last.and_then(|run| run.retry_at.map(|at| (at, run.day)))
        && now < window_end(run_day)
    {
        NextRun::Retry(at)
    } else if slot_unrun(last, day, hour, hour_at) {
        NextRun::Due(day)
    } else if hour < hour_at {
        NextRun::At(day)
    } else {
        NextRun::At(day.next())
    }
}

/// The fetched day: the last session with a price row in `daily_market`.
pub fn fetched_day(data_root: &Path) -> Result<Option<Date>> {
    let view = DataPlane::new(data_root)
        .open_view()
        .map_err(|error| Error::Op(format!("open the Data Plane: {error}")))?;
    Ok(view.daily_market_coverage().map(|c| c.last))
}

/// The last fetched day of the USD/JPY rate: the last `date` of `fx_usdjpy`.
fn fetched_fx_day(data_root: &Path) -> Result<Option<Date>> {
    let view = DataPlane::new(data_root)
        .open_view()
        .map_err(|error| Error::Op(format!("open the Data Plane: {error}")))?;
    Ok(view.fx_usdjpy_range().map(|(_, last)| last))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use serde_json::json;

    use super::*;
    use crate::fetch::DEAD;
    use crate::mock::Mock;
    use crate::queue::State;
    use crate::setup::Daily;

    const ENTITLEMENT: &str = "equities/bars/daily?code=72030&from=1900-01-01&to=1900-01-01";

    fn day(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    /// Seconds of `hour`:00 JST on `date`.
    fn jst(date: &str, hour: i64) -> i64 {
        i64::from(day(date).0) * 86_400 + (hour - 9) * 3600
    }

    fn entitled_through(end: &str) -> Mock {
        let message = format!("Your subscription covers the following dates: 2023-01-01 ~ {end}.");
        Mock::start(HashMap::from([(
            ENTITLEMENT.to_owned(),
            vec![(400, json!({ "message": message }).to_string())],
        )]))
    }

    /// J-Quants at `mock`; 日本銀行 and JPX at the same mock, which does not answer their
    /// checks (the run's parts are then `BOJ_HTTP_404` and `JPX_HTTP_404`: failures that a
    /// later try does not end).
    fn provider(mock: &Mock) -> Providers {
        Providers {
            jquants: Provider::at(Source::Jquants, &mock.base),
            boj: Provider::at(Source::Boj, &mock.base),
            jpx: Provider::jpx_at(&mock.base),
        }
    }

    fn publish_day(root: &Path, date: &str) {
        let body = json!({"data": [{"Date": date, "Code": "72030", "O": 1.0, "H": 1.0, "L": 1.0,
                                    "C": 1.0, "Vo": 1.0, "AdjFactor": 1.0}]});
        let plane = DataPlane::new(root);
        let mut ingest = plane.ingest().unwrap();
        ingest.add_daily_bars(body.to_string().as_bytes()).unwrap();
        ingest.publish().unwrap();
    }

    fn enable(root: &Path, start: &str) {
        let daily = Daily {
            enabled: true,
            start: Some(day(start)),
            ..Daily::default()
        };
        setup::write_daily(root, &daily).unwrap();
    }

    #[test]
    fn next_run_is_today_at_19_jst_until_it_ran() {
        let mut daily = Daily {
            enabled: true,
            start: Some(day("2026-01-05")),
            ..Daily::default()
        };
        let today = day("2026-10-21");
        assert_eq!(next_run(&daily, jst("2026-10-21", 8)), NextRun::At(today));
        assert_eq!(next_run(&daily, jst("2026-10-21", 20)), NextRun::Due(today));
        daily.last_run = Some(DailyRun {
            day: today,
            at: "2026-10-21T10:00:30Z".to_owned(),
            outcome: "UP_TO_DATE".to_owned(),
            task: None,
            retry_at: None,
            retries: 0,
            boj: None,
            jpx: None,
        });
        assert_eq!(
            next_run(&daily, jst("2026-10-21", 20)),
            NextRun::At(today.next())
        );
    }

    #[test]
    fn runs_once_a_day_from_19_jst_after_the_fetched_day() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        setup::write_credential(root, "secret-key").unwrap();
        setup::write_rate_limit(root, 60_000).unwrap();
        let mock = entitled_through("2024-01-10");
        let provider = provider(&mock);
        let queue = Queue::new(root);

        // Disabled: nothing, even at 19:00.
        assert_eq!(tick(root, &provider, jst("2024-01-11", 19)).unwrap(), None);
        enable(root, "2024-01-04");
        // Before 19:00 JST: nothing yet.
        assert_eq!(tick(root, &provider, jst("2024-01-11", 18)).unwrap(), None);
        assert!(mock.requests().is_empty());

        // Nothing fetched yet: from the plan's first day to the latest entitled day.
        let run = tick(root, &provider, jst("2024-01-11", 19))
            .unwrap()
            .unwrap();
        assert_eq!(
            (run.outcome.as_str(), run.day),
            ("QUEUED", day("2024-01-11"))
        );
        let task = queue.tasks().unwrap().pop().unwrap();
        assert_eq!(
            (task.from, task.to, task.origin),
            (day("2024-01-04"), day("2024-01-10"), Origin::Daily)
        );
        assert_eq!(Some(task.id), run.task);
        // Once a day.
        assert_eq!(tick(root, &provider, jst("2024-01-11", 23)).unwrap(), None);

        // The next day, while that task is still queued, the run waits for it.
        assert_eq!(tick(root, &provider, jst("2024-01-12", 19)).unwrap(), None);
        let claimed = queue.claim().unwrap().unwrap();
        queue.finish(claimed.id, Ok(())).unwrap();
        // From the day after the fetched day.
        publish_day(root, "2024-01-09");
        let run = tick(root, &provider, jst("2024-01-12", 20))
            .unwrap()
            .unwrap();
        assert_eq!(run.outcome, "QUEUED");
        let task = queue.tasks().unwrap().pop().unwrap();
        assert_eq!(
            (task.from, task.to, task.state),
            (day("2024-01-10"), day("2024-01-10"), State::Queued)
        );
        let claimed = queue.claim().unwrap().unwrap();
        queue.finish(claimed.id, Ok(())).unwrap();

        // Fetched through the latest day: nothing to queue.
        publish_day(root, "2024-01-10");
        let run = tick(root, &provider, jst("2024-01-13", 19))
            .unwrap()
            .unwrap();
        assert_eq!((run.outcome.as_str(), run.task), ("UP_TO_DATE", None));
        assert_eq!(setup::daily(root).unwrap().last_run, Some(run));
    }

    fn boj_body(dates: &[&str]) -> String {
        let days: Vec<u64> = dates
            .iter()
            .map(|d| d.replace('-', "").parse().unwrap())
            .collect();
        let values: Vec<f64> = dates.iter().map(|_| 150.0).collect();
        json!({"STATUS": 200, "NEXTPOSITION": null, "RESULTSET": [{"SERIES_CODE": "FXERD04",
               "VALUES": {"SURVEY_DATES": days, "VALUES": values}}]})
        .to_string()
    }

    fn publish_fx(root: &Path, date: &str) {
        let plane = DataPlane::new(root);
        let mut ingest = plane.ingest().unwrap();
        ingest
            .add_boj_usdjpy(boj_body(&[date]).as_bytes(), day(date), day(date))
            .unwrap();
        ingest.publish().unwrap();
    }

    /// The check of a run on 2024-01-11..=2024-01-15: the months from 40 days before.
    fn boj_check(month: &str) -> String {
        format!(
            "getDataCode?format=json&lang=jp&db=FM08&startDate=202312&endDate={month}&code=FXERD04"
        )
    }

    fn boj_latest(latest: &[&str]) -> Mock {
        let answers = latest.iter().map(|d| (200, boj_body(&[d]))).collect();
        Mock::start(HashMap::from([(boj_check("202401"), answers)]))
    }

    #[test]
    fn a_part_that_failed_with_no_response_is_tried_again_with_growing_waits_until_3_jst() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        prepared(root, "2024-01-10");
        // Saturday 2024-01-13 19:07: the Mac just woke, and nothing answers (no connection).
        let offline = Providers {
            jquants: Provider::at(Source::Jquants, DEAD),
            boj: Provider::at(Source::Boj, DEAD),
            jpx: Provider::jpx_at(DEAD),
        };
        let at = jst("2024-01-13", 19) + 7 * 60;
        let run = tick(root, &offline, at).unwrap().unwrap();
        assert_eq!(run.day, day("2024-01-13"));
        assert_eq!(run.outcome, "JQUANTS_NETWORK_ERROR");
        assert_eq!(run.boj.as_ref().unwrap().outcome, "BOJ_NETWORK_ERROR");
        assert_eq!(run.jpx.as_ref().unwrap().outcome, "JPX_FAILED");
        // The first wait is a minute.
        assert_eq!(run.retry_at, Some(at + RETRY_BACKOFF[0]));
        assert_eq!(
            next_run(&setup::daily(root).unwrap(), at + 30),
            NextRun::Retry(at + RETRY_BACKOFF[0])
        );
        // Not before its time.
        assert_eq!(tick(root, &offline, at + 30).unwrap(), None);
        // The connection is back, but for JPX: the check and 日本銀行 are done again, JPX is
        // too (it failed), and its failure keeps the retry going.
        let mock = entitled_through("2024-01-10");
        let jpx_offline = Providers {
            jpx: Provider::jpx_at(DEAD),
            ..provider(&mock)
        };
        let again = at + RETRY_BACKOFF[0];
        let run = tick(root, &jpx_offline, again).unwrap().unwrap();
        assert_eq!(run.outcome, "UP_TO_DATE");
        assert_eq!(run.boj.as_ref().unwrap().outcome, "BOJ_HTTP_404");
        assert_eq!(run.jpx.as_ref().unwrap().outcome, "JPX_FAILED");
        // The second wait is 5 minutes.
        assert_eq!(
            (run.retries, run.retry_at),
            (1, Some(again + RETRY_BACKOFF[1]))
        );
        // JPX now answers 404, and 日本銀行's 404: failures that a later try does not end are
        // not done again, and no retry is left.
        let online = provider(&mock);
        let run = tick(root, &online, again + RETRY_BACKOFF[1])
            .unwrap()
            .unwrap();
        assert_eq!(run.boj.as_ref().unwrap().outcome, "BOJ_HTTP_404");
        assert_eq!(run.jpx.as_ref().unwrap().outcome, "JPX_FAILED");
        assert_eq!(run.retry_at, None, "JPX_HTTP_404 is not retried");
        assert_eq!(tick(root, &online, again + 3600).unwrap(), None);

        // The waits grow: 1, 5, 15, 30 minutes, then 30 minutes until the end.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        prepared(root, "2024-01-10");
        let mut now = at;
        let mut waits = Vec::new();
        for _ in 0..7 {
            let run = tick(root, &offline, now).unwrap().unwrap();
            let next = run.retry_at.unwrap();
            waits.push(next - now);
            now = next;
        }
        assert_eq!(waits, [60, 300, 900, 1800, 1800, 1800, 1800]);

        // The retries end at 03:00 JST of the day after the run's day (a weekend run too).
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        prepared(root, "2024-01-10");
        tick(root, &offline, at).unwrap().unwrap();
        // The last check before 03:00 is the one whose next wait would end after it.
        let run = tick(root, &offline, jst("2024-01-14", 2) + 58 * 60)
            .unwrap()
            .unwrap();
        assert_eq!(
            (run.outcome.as_str(), run.retry_at),
            ("JQUANTS_NETWORK_ERROR", None)
        );
        assert_eq!(tick(root, &offline, jst("2024-01-14", 5)).unwrap(), None);
        // Sunday evening is the next slot.
        let run = tick(root, &offline, jst("2024-01-14", 19))
            .unwrap()
            .unwrap();
        assert_eq!(run.day, day("2024-01-14"));

        // A Mac that wakes after 03:00 checks the subscription (a catch-up), and does not add a
        // retry of the parts that failed: their outcome is kept.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        prepared(root, "2024-01-10");
        tick(root, &offline, at).unwrap().unwrap();
        let mock = entitled_through("2024-01-10");
        let online = provider(&mock);
        let run = tick_with(root, &online, jst("2024-01-14", 5), true)
            .unwrap()
            .unwrap();
        assert_eq!(run.outcome, "UP_TO_DATE");
        assert_eq!(run.boj.as_ref().unwrap().outcome, "BOJ_NETWORK_ERROR");
        assert_eq!(run.jpx.as_ref().unwrap().outcome, "JPX_FAILED");
        assert_eq!(run.retry_at, None);
    }

    #[test]
    fn a_failed_part_keeps_its_short_wait_when_the_day_is_not_published_either() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        prepared(root, "2024-01-10");
        // Thursday 2024-01-11 19:00: the subscription ends the 10th (one session behind:
        // NOT_PUBLISHED, 30 minutes), and 日本銀行 does not answer (no response).
        let mock = entitled_through("2024-01-10");
        let providers = Providers {
            boj: Provider::at(Source::Boj, DEAD),
            ..provider(&mock)
        };
        let at = jst("2024-01-11", 19);
        let run = tick(root, &providers, at).unwrap().unwrap();
        assert_eq!(run.outcome, NOT_PUBLISHED);
        assert_eq!(run.boj.as_ref().unwrap().outcome, "BOJ_NETWORK_ERROR");
        assert_eq!(
            run.retry_at,
            Some(at + RETRY_BACKOFF[0]),
            "the shorter wait"
        );
        // The next try goes up the ladder, still shorter than the 30 minutes of NOT_PUBLISHED.
        let again = at + RETRY_BACKOFF[0];
        let run = tick(root, &providers, again).unwrap().unwrap();
        assert_eq!(run.outcome, NOT_PUBLISHED);
        assert_eq!(run.retry_at, Some(again + RETRY_BACKOFF[1]));
        // 日本銀行 answers 404 (no retry for it): only the 30 minutes of NOT_PUBLISHED are left.
        let providers = provider(&mock);
        let later = again + RETRY_BACKOFF[1];
        let run = tick(root, &providers, later).unwrap().unwrap();
        assert_eq!(
            (run.outcome.as_str(), run.retry_at),
            (NOT_PUBLISHED, Some(later + RETRY_EVERY))
        );
    }

    #[test]
    fn a_429_is_not_a_failure_that_a_try_again_ends() {
        for code in [
            "JQUANTS_HTTP_503",
            "JQUANTS_NETWORK_ERROR",
            "BOJ_HTTP_500",
            "listing/stocks/delisted/: JPX_NETWORK_ERROR",
        ] {
            assert!(retryable_code(code), "{code}");
        }
        for code in [
            "JQUANTS_HTTP_429",
            "BOJ_HTTP_429",
            "listing/stocks/delisted/: JPX_HTTP_429",
            "JQUANTS_HTTP_401",
            "JPX_HTTP_404",
            "UP_TO_DATE",
            "QUEUED",
        ] {
            assert!(!retryable_code(code), "{code}");
        }
    }

    #[test]
    fn a_failed_daily_task_is_retried_by_the_tick_and_the_slot_waits_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        enable(root, "2024-01-04");
        let providers = Providers {
            jquants: Provider::at(Source::Jquants, DEAD),
            boj: Provider::at(Source::Boj, DEAD),
            jpx: Provider::jpx_at(DEAD),
        };
        let queue = Queue::new(root);
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-04"),
                day("2024-01-10"),
                Origin::Daily,
            )
            .unwrap();
        let task = queue.claim().unwrap().unwrap();
        queue
            .report(
                task.id,
                crate::queue::Progress::steps(2, 5),
                Some(day("2024-01-05")),
            )
            .unwrap();
        queue
            .finish(task.id, Err("JQUANTS_HTTP_503".into()))
            .unwrap();
        let at = clock::parse_utc_timestamp(queue.tasks().unwrap()[0].retry_at.as_deref().unwrap())
            .unwrap();
        // Waiting for the retry: the slot's run does not start (nothing is checked).
        assert_eq!(tick(root, &providers, at - 60).unwrap(), None);
        assert_eq!(queue.tasks().unwrap().len(), 1);
        assert_eq!(setup::daily(root).unwrap().last_run, None);
        // At its time the retry is queued, from the day after the last published one.
        assert_eq!(tick(root, &providers, at).unwrap(), None);
        let tasks = queue.tasks().unwrap();
        assert_eq!(tasks.len(), 2);
        assert_eq!(
            (
                tasks[1].from,
                tasks[1].to,
                tasks[1].origin,
                tasks[1].attempt
            ),
            (day("2024-01-06"), day("2024-01-10"), Origin::Daily, 1)
        );
        assert_eq!(tasks[0].resumed_by, Some(tasks[1].id));
    }

    #[test]
    fn boj_follows_from_the_last_fetched_day() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        setup::write_credential(root, "secret-key").unwrap();
        setup::write_rate_limit(root, 60_000).unwrap();
        enable(root, "2024-01-04");
        publish_day(root, "2024-01-10");
        let jquants = entitled_through("2024-01-10");
        let boj = boj_latest(&["2024-01-09", "2024-01-10", "2024-01-10"]);
        let providers = Providers {
            jquants: Provider::at(Source::Jquants, &jquants.base),
            boj: Provider::at(Source::Boj, &boj.base),
            jpx: Provider::jpx_at(DEAD),
        };
        let queue = Queue::new(root);

        // Nothing fetched yet: from a month before the daily fetch's first day, queued before
        // the J-Quants part.
        let run = tick(root, &providers, jst("2024-01-11", 19))
            .unwrap()
            .unwrap();
        let task = queue.tasks().unwrap().pop().unwrap();
        assert_eq!(
            (run.outcome.as_str(), run.boj),
            (
                // Thursday 19:00 with the subscription through Wednesday: not published yet.
                NOT_PUBLISHED,
                Some(BojRun {
                    outcome: "QUEUED".to_owned(),
                    task: Some(task.id)
                })
            )
        );
        assert_eq!(
            (task.source, task.from, task.to, task.origin),
            (
                Source::Boj,
                day("2023-12-04"),
                day("2024-01-09"),
                Origin::Daily
            )
        );

        // While that task is queued, the 日本銀行 part waits for it; J-Quants still runs.
        let run = tick(root, &providers, jst("2024-01-12", 19))
            .unwrap()
            .unwrap();
        assert_eq!(run.outcome, "UP_TO_DATE");
        assert_eq!(run.boj.unwrap().outcome, "BOJ_TASK_ACTIVE");
        let claimed = queue.claim().unwrap().unwrap();
        queue.finish(claimed.id, Ok(())).unwrap();

        // From the day after the last fetched day.
        publish_fx(root, "2024-01-09");
        let run = tick(root, &providers, jst("2024-01-13", 19))
            .unwrap()
            .unwrap();
        let task = queue.tasks().unwrap().pop().unwrap();
        assert_eq!(run.boj.unwrap().outcome, "QUEUED");
        assert_eq!((task.from, task.to), (day("2024-01-10"), day("2024-01-10")));
        let claimed = queue.claim().unwrap().unwrap();
        queue.finish(claimed.id, Ok(())).unwrap();

        // Fetched through the latest day: nothing to queue.
        publish_fx(root, "2024-01-10");
        let run = tick(root, &providers, jst("2024-01-14", 19))
            .unwrap()
            .unwrap();
        assert_eq!(run.boj.unwrap().outcome, "UP_TO_DATE");
        assert_eq!(boj.requests().len(), 3);

        // A failed check is the 日本銀行 part of the day's run.
        let run = tick(root, &provider(&jquants), jst("2024-01-15", 19))
            .unwrap()
            .unwrap();
        assert_eq!(run.boj.unwrap().outcome, "BOJ_HTTP_404");
    }

    #[test]
    fn a_failed_check_is_the_days_run() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        enable(root, "2024-01-04");
        let mock = entitled_through("2024-01-10");
        let run = tick(root, &provider(&mock), jst("2024-01-11", 19))
            .unwrap()
            .unwrap();
        assert_eq!(run.outcome, "JQUANTS_CREDENTIAL_MISSING");
        assert!(Queue::new(root).tasks().unwrap().is_empty());
        assert_eq!(
            tick(root, &provider(&mock), jst("2024-01-11", 21)).unwrap(),
            None
        );
    }

    #[test]
    fn a_coverage_answer_without_the_free_form_reads_7203s_bars() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        setup::write_credential(root, "secret-key").unwrap();
        setup::write_rate_limit(root, 60_000).unwrap();
        let bar = |date: &str| json!({"Date": date, "Code": "72030", "C": 1.0});
        for first in [
            (200, json!({"data": []})),
            (
                400,
                json!({"message": "Your subscription covers the following dates: 2021-10-25 ~ "}),
            ),
        ] {
            let mock = Mock::start(HashMap::from([
                (ENTITLEMENT.to_owned(), vec![(first.0, first.1.to_string())]),
                (
                    "equities/bars/daily?code=72030".to_owned(),
                    vec![(
                        200,
                        json!({"data": [bar("2021-10-25"), bar("2026-10-23"), bar("2024-01-04")]})
                            .to_string(),
                    )],
                ),
            ]));
            assert_eq!(
                fetch::check_jquants(root, &provider(&mock).jquants),
                Ok((day("2021-10-25"), day("2026-10-23")))
            );
        }
        let none = Mock::start(HashMap::from([
            (
                ENTITLEMENT.to_owned(),
                vec![(200, json!({"data": []}).to_string())],
            ),
            (
                "equities/bars/daily?code=72030".to_owned(),
                vec![(200, json!({"data": []}).to_string())],
            ),
        ]));
        assert_eq!(
            fetch::check_jquants(root, &provider(&none).jquants),
            Err("JQUANTS_COVERAGE_NOT_VERIFIED".to_owned())
        );
    }

    /// J-Quants whose check is answered with the subscription's end in turn (the last one
    /// repeatedly).
    fn entitled_in_turn(ends: &[&str]) -> Mock {
        let answers = ends
            .iter()
            .map(|end| {
                let message =
                    format!("Your subscription covers the following dates: 2023-01-01 ~ {end}.");
                (400, json!({ "message": message }).to_string())
            })
            .collect();
        Mock::start(HashMap::from([(ENTITLEMENT.to_owned(), answers)]))
    }

    fn prepared(root: &Path, fetched: &str) {
        setup::write_credential(root, "secret-key").unwrap();
        setup::write_rate_limit(root, 60_000).unwrap();
        enable(root, "2024-01-04");
        publish_day(root, fetched);
    }

    #[test]
    fn the_expected_day_is_the_last_weekday_the_hour_has_passed() {
        // 2024-01-12 is a Friday.
        assert_eq!(expected_day(jst("2024-01-12", 19), 19), day("2024-01-12"));
        assert_eq!(expected_day(jst("2024-01-12", 18), 19), day("2024-01-11"));
        assert_eq!(expected_day(jst("2024-01-13", 20), 19), day("2024-01-12"));
        assert_eq!(expected_day(jst("2024-01-14", 23), 19), day("2024-01-12"));
        // Monday before the hour is still the Friday.
        assert_eq!(expected_day(jst("2024-01-15", 8), 19), day("2024-01-12"));
        assert_eq!(expected_day(jst("2024-01-15", 21), 21), day("2024-01-15"));
        assert_eq!(expected_day(jst("2024-01-15", 20), 21), day("2024-01-12"));
    }

    #[test]
    fn a_subscription_one_session_behind_is_checked_again_until_it_catches_up() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        prepared(root, "2024-01-10");
        // Thursday 2024-01-11: at 19:00 and 19:30 the subscription ends on the 10th, at 20:00
        // on the 11th.
        let mock = entitled_in_turn(&["2024-01-10", "2024-01-10", "2024-01-11"]);
        let providers = provider(&mock);
        let queue = Queue::new(root);

        let at = jst("2024-01-11", 19);
        let run = tick(root, &providers, at).unwrap().unwrap();
        assert_eq!(
            (run.outcome.as_str(), run.day),
            (NOT_PUBLISHED, day("2024-01-11"))
        );
        assert_eq!(run.retry_at, Some(at + RETRY_EVERY));
        assert!(queue.tasks().unwrap().is_empty());
        assert_eq!(
            next_run(&setup::daily(root).unwrap(), at),
            NextRun::Retry(at + RETRY_EVERY)
        );
        // Not before the retry time.
        assert_eq!(tick(root, &providers, at + RETRY_EVERY - 1).unwrap(), None);
        // The retry: still not published; it keeps the first run's 日本銀行 part.
        let first_boj = run.boj.clone();
        let run = tick(root, &providers, at + RETRY_EVERY).unwrap().unwrap();
        assert_eq!(run.outcome, NOT_PUBLISHED);
        assert_eq!(run.boj, first_boj);
        // Published: queued from the day after the fetched day, and no more retries.
        let run = tick(root, &providers, at + 2 * RETRY_EVERY)
            .unwrap()
            .unwrap();
        assert_eq!((run.outcome.as_str(), run.retry_at), ("QUEUED", None));
        let task = queue.tasks().unwrap().pop().unwrap();
        assert_eq!((task.from, task.to), (day("2024-01-11"), day("2024-01-11")));
        assert_eq!(tick(root, &providers, at + 3 * RETRY_EVERY).unwrap(), None);
    }

    #[test]
    fn the_retry_goes_on_past_midnight_and_ends_at_3_jst() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        prepared(root, "2024-01-10");
        let mock = entitled_through("2024-01-10");
        let providers = provider(&mock);

        let at = jst("2024-01-11", 19);
        tick(root, &providers, at).unwrap().unwrap();
        // 00:30 on the 12th: the run is recorded for the slot of the 11th.
        let run = tick(root, &providers, jst("2024-01-12", 0) + 1800)
            .unwrap()
            .unwrap();
        assert_eq!(
            (run.outcome.as_str(), run.day),
            (NOT_PUBLISHED, day("2024-01-11"))
        );
        // The last check before 03:00 sets no further retry.
        let run = tick(root, &providers, jst("2024-01-12", 2) + 45 * 60)
            .unwrap()
            .unwrap();
        assert_eq!((run.outcome.as_str(), run.retry_at), (NOT_PUBLISHED, None));
        assert_eq!(tick(root, &providers, jst("2024-01-12", 5)).unwrap(), None);
        // The evening of the 12th is a new slot.
        let run = tick(root, &providers, jst("2024-01-12", 19))
            .unwrap()
            .unwrap();
        assert_eq!(run.day, day("2024-01-12"));
    }

    #[test]
    fn a_subscription_further_behind_is_up_to_date_as_before() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        prepared(root, "2024-01-08");
        // Thursday 2024-01-11, the subscription ends on Monday the 8th: a lagging plan.
        let mock = entitled_through("2024-01-08");
        let run = tick(root, &provider(&mock), jst("2024-01-11", 19))
            .unwrap()
            .unwrap();
        assert_eq!((run.outcome.as_str(), run.retry_at), ("UP_TO_DATE", None));
    }

    #[test]
    fn a_missed_evening_is_run_when_the_service_ticks_in_the_morning() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        prepared(root, "2024-01-09");
        let mock = entitled_through("2024-01-10");
        let providers = provider(&mock);
        // Never run: it waits for the first hour.
        assert_eq!(tick(root, &providers, jst("2024-01-11", 8)).unwrap(), None);
        let mut daily = setup::daily(root).unwrap();
        let ran = |day_text: &str| DailyRun {
            day: day(day_text),
            at: "2024-01-09T10:00:00Z".to_owned(),
            outcome: "UP_TO_DATE".to_owned(),
            task: None,
            retry_at: None,
            retries: 0,
            boj: None,
            jpx: None,
        };
        // The evening of the 10th ran: nothing to catch up on the morning of the 11th.
        daily.last_run = Some(ran("2024-01-10"));
        setup::write_daily(root, &daily).unwrap();
        assert_eq!(tick(root, &providers, jst("2024-01-11", 8)).unwrap(), None);
        // The evening of the 10th did not (the last run was the 9th's): run now, for the 10th.
        daily.last_run = Some(ran("2024-01-09"));
        setup::write_daily(root, &daily).unwrap();
        assert_eq!(
            next_run(&daily, jst("2024-01-11", 8)),
            NextRun::Due(day("2024-01-11"))
        );
        let run = tick(root, &providers, jst("2024-01-11", 8))
            .unwrap()
            .unwrap();
        assert_eq!(
            (run.outcome.as_str(), run.day),
            ("QUEUED", day("2024-01-10"))
        );
    }

    #[test]
    fn a_starting_service_catches_up_when_the_fetched_day_is_behind() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        prepared(root, "2024-01-09");
        let mock = entitled_through("2024-01-10");
        let providers = provider(&mock);
        let mut daily = setup::daily(root).unwrap();
        // The 10th's slot ran (NOT_PUBLISHED, its window over); the Service was off since.
        daily.last_run = Some(DailyRun {
            day: day("2024-01-10"),
            at: "2024-01-10T10:00:00Z".to_owned(),
            outcome: NOT_PUBLISHED.to_owned(),
            task: None,
            retry_at: None,
            retries: 0,
            boj: None,
            jpx: None,
        });
        setup::write_daily(root, &daily).unwrap();
        let morning = jst("2024-01-11", 8);
        assert_eq!(tick(root, &providers, morning).unwrap(), None);
        let run = tick_with(root, &providers, morning, true).unwrap().unwrap();
        assert_eq!(run.outcome, "QUEUED");
        // Up to date: a starting Service does not run again.
        let claimed = Queue::new(root).claim().unwrap().unwrap();
        Queue::new(root).finish(claimed.id, Ok(())).unwrap();
        publish_day(root, "2024-01-10");
        assert_eq!(
            tick_with(root, &providers, morning + 60, true).unwrap(),
            None
        );
    }

    #[test]
    fn a_catch_up_on_a_holiday_is_the_check_alone_and_not_more_than_every_30_minutes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        prepared(root, "2024-01-10");
        // The subscription ends on Wednesday the 10th, as on a Thursday that is a holiday.
        let mock = entitled_through("2024-01-10");
        let providers = provider(&mock);
        let boj = BojRun {
            outcome: "UP_TO_DATE".to_owned(),
            task: None,
        };
        let jpx = crate::delisting::JpxRun {
            outcome: "UP_TO_DATE".to_owned(),
            failures: Vec::new(),
            archives: 0,
            history_archives: 0,
        };
        // The evening's run waited until its window ended (03:00 JST on the 12th).
        setup::update_daily(root, |d| {
            d.last_run = Some(DailyRun {
                day: day("2024-01-11"),
                at: "2024-01-11T18:00:00Z".to_owned(),
                outcome: NOT_PUBLISHED.to_owned(),
                task: None,
                retry_at: None,
                retries: 0,
                boj: Some(boj.clone()),
                jpx: Some(jpx.clone()),
            });
        })
        .unwrap();
        let opened = jst("2024-01-12", 9);
        let run = tick_with(root, &providers, opened, true).unwrap().unwrap();
        assert_eq!((run.outcome.as_str(), run.retry_at), (NOT_PUBLISHED, None));
        // The 日本銀行 and JPX parts are the slot's, not asked again.
        assert_eq!((run.boj, run.jpx), (Some(boj), Some(jpx)));
        assert_eq!(mock.requests().len(), 1);
        // Another wake within 30 minutes asks nothing; after them, the check alone again.
        assert_eq!(
            tick_with(root, &providers, opened + 600, true).unwrap(),
            None
        );
        assert_eq!(mock.requests().len(), 1);
        tick_with(root, &providers, opened + RETRY_EVERY, true)
            .unwrap()
            .unwrap();
        assert_eq!(mock.requests().len(), 2);
    }

    #[test]
    fn the_hour_is_a_setting() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        prepared(root, "2024-01-09");
        setup::update_daily(root, |d| d.hour_jst = Some(21)).unwrap();
        let mock = entitled_through("2024-01-10");
        let providers = provider(&mock);
        assert_eq!(tick(root, &providers, jst("2024-01-11", 20)).unwrap(), None);
        let run = tick(root, &providers, jst("2024-01-11", 21))
            .unwrap()
            .unwrap();
        assert_eq!(run.outcome, "QUEUED");
    }

    /// The state after the handbook's 「取得したデータだけ消す」 (docs/handbook/02-data.md): the Data
    /// Plane is gone, `daily.json`, the key and `queue.json` stay, and the day's run was done
    /// before.
    fn data_deleted_after_the_days_run(root: &Path) {
        prepared(root, "2024-01-11");
        let mock = entitled_through("2024-01-11");
        let run = tick(root, &provider(&mock), jst("2024-01-11", 19))
            .unwrap()
            .unwrap();
        assert_eq!(run.outcome, "UP_TO_DATE");
        std::fs::remove_dir_all(root.join("data-plane")).unwrap();
    }

    fn jquants_tasks(root: &Path) -> Vec<(Date, Date)> {
        Queue::new(root)
            .tasks()
            .unwrap()
            .into_iter()
            .filter(|task| task.source == Source::Jquants)
            .map(|task| (task.from, task.to))
            .collect()
    }

    #[test]
    fn after_the_data_is_deleted_the_next_run_fetches_again_from_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        data_deleted_after_the_days_run(root);
        let mock = entitled_through("2024-01-12");
        let providers = provider(&mock);
        // The same slot has run already: a restart in the evening does not fetch.
        assert_eq!(tick(root, &providers, jst("2024-01-11", 21)).unwrap(), None);
        assert!(jquants_tasks(root).is_empty());
        // The next slot: nothing is fetched yet, so the plan's first day is the start again.
        let run = tick(root, &providers, jst("2024-01-12", 19))
            .unwrap()
            .unwrap();
        assert_eq!(run.outcome, "QUEUED");
        assert_eq!(
            jquants_tasks(root),
            vec![(day("2024-01-04"), day("2024-01-12"))]
        );
    }

    #[test]
    fn after_the_data_is_deleted_a_missed_slot_runs_at_the_first_tick_of_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        data_deleted_after_the_days_run(root);
        let mock = entitled_through("2024-01-12");
        // The Service was stopped over the evening of the 12th: the first tick on the 13th
        // runs that slot, and fetches from the start.
        let run = tick_with(root, &provider(&mock), jst("2024-01-13", 8), true)
            .unwrap()
            .unwrap();
        assert_eq!(run.outcome, "QUEUED");
        assert_eq!(
            jquants_tasks(root),
            vec![(day("2024-01-04"), day("2024-01-12"))]
        );
    }

    #[test]
    fn after_the_data_is_deleted_nothing_is_fetched_when_the_daily_fetch_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        data_deleted_after_the_days_run(root);
        setup::update_daily(root, |daily| daily.enabled = false).unwrap();
        let mock = entitled_through("2024-01-12");
        let providers = provider(&mock);
        let before = mock.requests().len();
        for at in [jst("2024-01-12", 19), jst("2024-01-13", 8)] {
            assert_eq!(tick_with(root, &providers, at, true).unwrap(), None);
        }
        assert_eq!(mock.requests().len(), before);
        assert!(jquants_tasks(root).is_empty());
    }

    #[test]
    fn after_the_data_is_deleted_no_j_quants_task_is_queued_without_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        data_deleted_after_the_days_run(root);
        std::fs::remove_file(crate::fetch::credential_path(root)).unwrap();
        let mock = entitled_through("2024-01-12");
        let before = mock.requests().len();
        let run = tick(root, &provider(&mock), jst("2024-01-12", 19))
            .unwrap()
            .unwrap();
        assert_eq!(run.outcome, "JQUANTS_CREDENTIAL_MISSING");
        assert!(jquants_tasks(root).is_empty());
        // No request went to J-Quants (the entitlement check needs the key).
        assert!(
            mock.requests()[before..]
                .iter()
                .all(|path| !path.contains("equities/"))
        );
    }

    #[test]
    fn disabling_during_the_check_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_owned();
        enable(&root, "2024-01-04");
        setup::write_credential(&root, "secret-key").unwrap();
        setup::write_rate_limit(&root, 60_000).unwrap();
        // A provider that, while answering the check, lets the screen disable the daily fetch.
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let screen_root = root.clone();
        let server = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let (mut stream, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut buf = [0u8; 1024];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = stream.read(&mut buf).unwrap();
                head.extend_from_slice(&buf[..n]);
            }
            setup::update_daily(&screen_root, |d| d.enabled = false).unwrap();
            let body = json!({"message":
                "Your subscription covers the following dates: 2023-01-01 ~ 2024-01-10."})
            .to_string();
            write!(
                stream,
                "HTTP/1.1 400 X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let boj = Mock::start(HashMap::new());
        let run = tick(
            &root,
            &Providers {
                jquants: Provider::at(Source::Jquants, &base),
                boj: Provider::at(Source::Boj, &boj.base),
                jpx: Provider::jpx_at(DEAD),
            },
            jst("2024-01-11", 19),
        )
        .unwrap()
        .unwrap();
        server.join().unwrap();
        assert_eq!(run.outcome, "QUEUED");
        let daily = setup::daily(&root).unwrap();
        assert!(!daily.enabled, "the screen's disable was overwritten");
        assert_eq!(daily.last_run, Some(run));
    }
}
