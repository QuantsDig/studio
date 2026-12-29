//! The daily batch's compute (docs/spec/data.md §1.1): after the daily fetch has published a
//! day D, the stored states (the derived store), the running Paper Tradings and D's report are
//! brought to D once, from the compute hour (`daily.json` `compute_hour_jst`, [`HOUR_JST`] when
//! absent) of the night after, i.e. after the 確報 (about 24:30) of D is out. It does not
//! depend on the fetch's task ending: a tick of the Service looks at the Data Plane's last day
//! and `daily.json`'s `compute`, so a Service or Mac that was off at that hour runs it as soon
//! as it ticks again, and a failed compute is run again at a later tick.
//!
//! The work is idempotent (the derived store follows the days it has, a Trading is run to the
//! view's last day, a day's report is made once), so a repeated run changes nothing.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use qrp_data::Date;
use qrp_data::schedule::{Priority, Weight};
use serde_json::json;

use crate::clock;
use crate::daily;
use crate::error::Result;
use crate::features::Previews;
use crate::notify::Notifier;
use crate::queue::{Queue, Source};
use crate::setup::{self, ComputeRun};

/// The JST hour from which the compute of the day before is due.
pub const HOUR_JST: u32 = 1;
/// A compute whose derived store failed is run again after this long, in seconds.
pub const RETRY_EVERY: i64 = 30 * 60;
/// The most runs of one day's compute.
pub const MAX_ATTEMPTS: u32 = 3;
/// The outcome of a compute that brought everything to the day.
pub const DONE: &str = "DONE";
/// The outcome of a compute whose derived store failed (the error itself goes to the
/// Service log).
pub const DERIVED_FAILED: &str = "DERIVED_FAILED";
/// The log outcome of a compute that stopped because the Data Plane moved while it ran.
pub const DATA_MOVED: &str = "DATA_MOVED";
/// How often the scheduler looks at the clock.
const TICK: Duration = Duration::from_secs(30);

/// The JST hour from which the compute is due under `daily`'s setting.
pub fn hour_of(daily: &setup::Daily) -> u32 {
    daily
        .compute_hour_jst
        .filter(|hour| *hour < 24)
        .unwrap_or(HOUR_JST)
}

/// When the compute of the day `fetched` is due (seconds since the epoch), the fetch being due
/// from `fetch_hour` and the compute from `hour`: the first `hour` o'clock (JST) strictly
/// after the fetch hour of `fetched` itself, so the night after when the compute hour is the
/// fetch hour or before it.
pub fn due_at(fetched: Date, hour: u32, fetch_hour: u32) -> i64 {
    let day = if hour > fetch_hour {
        fetched.0
    } else {
        fetched.0 + 1
    };
    // JST is UTC+9.
    i64::from(day) * 86_400 + i64::from(hour) * 3600 - 9 * 3600
}

/// Whether the compute of `fetched` (the Data Plane's last day) has to run at `now`, given
/// the last run recorded in `daily` (`daily.json`'s `compute`).
fn due(daily: &setup::Daily, fetched: Date, now: i64) -> bool {
    if now < due_at(fetched, hour_of(daily), daily::hour_of(daily)) {
        return false;
    }
    match &daily.compute {
        Some(run) if run.day == fetched => {
            run.outcome != DONE && run.retry_at.is_some_and(|at| now >= at)
        }
        Some(run) => run.day < fetched,
        None => true,
    }
}

/// One tick of the scheduler thread: a failure, or a panic, is logged and the thread goes on to
/// the next tick (a panic that ended the thread would stop the compute of every later day
/// until the Service restarts).
fn guarded(tick: impl FnOnce() -> Result<Option<ComputeRun>>) {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(tick)) {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => eprintln!("qrp compute: {error}"),
        Err(_) => eprintln!("qrp compute: the tick panicked; the next tick runs as usual"),
    }
}

/// Starts the scheduler thread of the compute.
pub fn spawn(
    data_root: PathBuf,
    previews: Arc<Previews>,
    build_id: String,
    notifier: Arc<Notifier>,
) {
    thread::spawn(move || {
        loop {
            guarded(|| {
                tick(
                    &data_root,
                    &previews,
                    &build_id,
                    &notifier,
                    clock::now_secs(),
                )
            });
            thread::sleep(TICK);
        }
    });
}

/// Whether the Data Plane is no longer what the compute of `fetched` started from: its last
/// day moved, or a J-Quants or 日本銀行 task is waiting or running again. Logged when it is.
fn moved(data_root: &Path, queue: &Queue, fetched: Date) -> Result<bool> {
    let moved = daily::fetched_day(data_root)? != Some(fetched)
        || queue.active(Source::Jquants)?
        || queue.active(Source::Boj)?;
    if moved {
        eprintln!(
            "{}",
            json!({"event": "compute", "day": fetched.to_string(), "outcome": DATA_MOVED})
        );
    }
    Ok(moved)
}

/// Runs the compute when it is due at `now` (seconds since the epoch): the daily fetch is
/// enabled, no J-Quants or 日本銀行 task is waiting or running, and the Data Plane's last day
/// has not been computed. Returns the run it recorded, if any.
pub fn tick(
    data_root: &Path,
    previews: &Previews,
    build_id: &str,
    notifier: &Notifier,
    now: i64,
) -> Result<Option<ComputeRun>> {
    let daily = setup::daily(data_root)?;
    if !daily.enabled {
        return Ok(None);
    }
    let Some(fetched) = daily::fetched_day(data_root)? else {
        return Ok(None);
    };
    if !due(&daily, fetched, now) {
        return Ok(None);
    }
    let queue = Queue::new(data_root);
    if queue.active(Source::Jquants)? || queue.active(Source::Boj)? {
        return Ok(None);
    }
    // A batch job: it yields to live judgements and Previews at its safe points.
    // A fetch may publish the next day while this runs (the daily fetch queues it right
    // after the check above). The stages below read the Data Plane's last day when they
    // start, so the data is checked again before each: when it moved, nothing more is done
    // and nothing is recorded, and the next day is computed from its own time on.
    let updated = previews.run(Priority::Batch, Weight::Heavy, |_| {
        crate::derived::update(data_root)
    });
    let derived_ok = match updated {
        Ok(report) => {
            eprintln!("{report}");
            true
        }
        Err(error) => {
            eprintln!(
                "{}",
                json!({"event": "derived", "error": error.to_string()})
            );
            false
        }
    };
    if moved(data_root, &queue, fetched)? {
        return Ok(None);
    }
    // Then every running Paper Trading is run to the published day and its journal gets the
    // day (trading.md §4). Also a batch job.
    previews.run(Priority::Batch, Weight::Heavy, |_| {
        crate::tradings::advance_all(data_root, build_id)
    });
    // And every operation the daily batch advances (docs/spec/operations.md §6): one that
    // stops does not hold back the others.
    previews.run(Priority::Batch, Weight::Heavy, |_| {
        crate::operations::advance_all(data_root, build_id)
    });
    if moved(data_root, &queue, fetched)? {
        return Ok(None);
    }
    // Then the report of the published day: made within the slot, sent once outside it, so a
    // slow LINE or SMTP server holds no compute (trading.md §8).
    if let Some(made) = previews.run(Priority::Batch, Weight::Heavy, |_| {
        crate::report::make(data_root)
    }) {
        crate::report::send(data_root, notifier, made);
    }
    if moved(data_root, &queue, fetched)? {
        return Ok(None);
    }
    let attempts = daily
        .compute
        .as_ref()
        .filter(|run| run.day == fetched)
        .map_or(0, |run| run.attempts)
        + 1;
    let run = ComputeRun {
        day: fetched,
        at: clock::utc_timestamp(now),
        outcome: if derived_ok { DONE } else { DERIVED_FAILED }.to_owned(),
        attempts,
        retry_at: (!derived_ok && attempts < MAX_ATTEMPTS).then_some(now + RETRY_EVERY),
    };
    // Only the run is recorded: the screen may have changed the rest meanwhile.
    setup::update_daily(data_root, |daily| daily.compute = Some(run.clone()))?;
    Ok(Some(run))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::Daily;

    fn day(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    /// JST `hour` o'clock of `date` as seconds since the epoch.
    fn jst(date: &str, hour: i64) -> i64 {
        i64::from(day(date).0) * 86_400 + hour * 3600 - 9 * 3600
    }

    fn enabled() -> Daily {
        Daily {
            enabled: true,
            ..Daily::default()
        }
    }

    fn computed(day: &str, outcome: &str, retry_at: Option<i64>) -> Option<ComputeRun> {
        Some(ComputeRun {
            day: Date::parse(day).unwrap(),
            at: "2024-01-06T00:00:00Z".to_owned(),
            outcome: outcome.to_owned(),
            attempts: 1,
            retry_at,
        })
    }

    #[test]
    fn a_tick_that_fails_or_panics_does_not_end_the_scheduler_thread() {
        // `guarded` returns for an error and for a panic alike (the loop then sleeps and ticks).
        guarded(|| Err(crate::error::Error::Op("a failed tick".into())));
        guarded(|| panic!("a panicking tick"));
        guarded(|| Ok(None));
    }

    #[test]
    fn the_compute_is_due_from_the_compute_hour_of_the_night_after_the_fetched_day() {
        // The default: fetch from 19:00, compute from 01:00 of the next day.
        assert_eq!(due_at(day("2024-01-05"), 1, 19), jst("2024-01-06", 1));
        // A compute hour after the fetch hour is the fetched day's own; the fetch hour itself
        // is not (the compute follows the fetch).
        assert_eq!(due_at(day("2024-01-05"), 19, 19), jst("2024-01-06", 19));
        assert_eq!(due_at(day("2024-01-05"), 20, 19), jst("2024-01-05", 20));
        assert_eq!(due_at(day("2024-01-05"), 22, 19), jst("2024-01-05", 22));
        assert_eq!(due_at(day("2024-01-05"), 0, 19), jst("2024-01-06", 0));
    }

    #[test]
    fn a_day_is_computed_once_and_a_failed_one_is_run_again_after_its_retry_time() {
        let fetched = day("2024-01-05");
        let daily = enabled();
        // Not before the hour, whatever was computed.
        assert!(!due(&daily, fetched, jst("2024-01-05", 23)));
        assert!(!due(&daily, fetched, jst("2024-01-06", 0)));
        // From the hour: never computed.
        assert!(due(&daily, fetched, jst("2024-01-06", 1)));
        // Computed days before: due.
        let before = Daily {
            compute: computed("2024-01-04", DONE, None),
            ..enabled()
        };
        assert!(due(&before, fetched, jst("2024-01-06", 1)));
        // Done: not again, however late the tick is.
        let done = Daily {
            compute: computed("2024-01-05", DONE, None),
            ..enabled()
        };
        assert!(!due(&done, fetched, jst("2024-01-06", 1)));
        assert!(!due(&done, fetched, jst("2024-01-08", 12)));
        // Failed: again from the retry time only; given up (no retry time), never.
        let failed = Daily {
            compute: computed(
                "2024-01-05",
                DERIVED_FAILED,
                Some(jst("2024-01-06", 1) + RETRY_EVERY),
            ),
            ..enabled()
        };
        assert!(!due(&failed, fetched, jst("2024-01-06", 1) + 60));
        assert!(due(&failed, fetched, jst("2024-01-06", 1) + RETRY_EVERY));
        let given_up = Daily {
            compute: computed("2024-01-05", DERIVED_FAILED, None),
            ..enabled()
        };
        assert!(!due(&given_up, fetched, jst("2024-01-08", 12)));
        // The next fetched day is computed even after a given-up day.
        assert!(due(&given_up, day("2024-01-09"), jst("2024-01-10", 1)));
    }

    fn publish_day(root: &Path, date: &str) {
        let body = serde_json::json!({"data": [{"Date": date, "Code": "72030", "O": 1.0,
            "H": 1.0, "L": 1.0, "C": 1.0, "Vo": 1.0, "AdjFactor": 1.0}]});
        let plane = qrp_data::DataPlane::new(root);
        let mut ingest = plane.ingest().unwrap();
        ingest.add_daily_bars(body.to_string().as_bytes()).unwrap();
        ingest.publish().unwrap();
    }

    #[test]
    fn a_compute_stops_when_the_next_day_is_published_or_a_fetch_is_queued_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        publish_day(root, "2024-01-04");
        let queue = Queue::new(root);
        assert!(!moved(root, &queue, day("2024-01-04")).unwrap());
        // A fetch queued (and running) after the compute started.
        let task = queue
            .enqueue(
                Source::Jquants,
                day("2024-01-05"),
                day("2024-01-05"),
                crate::queue::Origin::Daily,
            )
            .unwrap();
        assert!(moved(root, &queue, day("2024-01-04")).unwrap());
        queue.claim().unwrap();
        queue.finish(task.id, Ok(())).unwrap();
        assert!(!moved(root, &queue, day("2024-01-04")).unwrap());
        // The next day published.
        publish_day(root, "2024-01-05");
        assert!(moved(root, &queue, day("2024-01-04")).unwrap());
        assert!(!moved(root, &queue, day("2024-01-05")).unwrap());
    }

    #[test]
    fn the_hour_is_a_setting() {
        let mut daily = enabled();
        assert_eq!(hour_of(&daily), 1);
        daily.compute_hour_jst = Some(5);
        assert_eq!(hour_of(&daily), 5);
        assert!(!due(&daily, day("2024-01-05"), jst("2024-01-06", 4)));
        assert!(due(&daily, day("2024-01-05"), jst("2024-01-06", 5)));
    }
}
