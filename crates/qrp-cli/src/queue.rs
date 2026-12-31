//! The Queue of fetch tasks (docs/spec/runtime.md §2), persisted in the data root.
//!
//! - `queue.json`: every task, replaced atomically (a synced temporary file and a rename).
//! - `queue.lock`: held exclusively for each read-modify-write of `queue.json`.
//!
//! A task goes `QUEUED` → `RUNNING` → `COMPLETED` / `FAILED`. A `RUNNING` task whose Service
//! was stopped becomes `FAILED` (`INTERRUPTED`); one whose Service died otherwise becomes
//! `FAILED` (`WORKER_LOST`) when the next Service starts. Neither is retried automatically.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use qrp_data::Date;
use serde::{Deserialize, Serialize};

use crate::clock;
use crate::error::{Context, Error, Result};
use crate::home::replace_file;

/// The reason of a task that was `RUNNING` when `stop` stopped its Service.
pub const INTERRUPTED: &str = "INTERRUPTED";
/// The reason of a task that was `RUNNING` when its Service died without `stop`.
pub const WORKER_LOST: &str = "WORKER_LOST";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// J-Quants daily bars, master and calendar of every instrument.
    Jquants,
    /// 日本銀行 USD/JPY spot at 17:00 (`FXERD04`).
    Boj,
    /// FRED DEXJPUS, replaced by [`Source::Boj`] (2026-10-25). Kept only so that the Queue's
    /// earlier tasks are still read: nothing queues it, its task is not resumed, and the
    /// Worker fails a queued one with [`RETIRED`].
    Fred,
}

/// The reason of a task of a source that is no longer fetched ([`Source::Fred`]).
pub const RETIRED: &str = "SOURCE_RETIRED";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum State {
    Queued,
    Running,
    Completed,
    Failed,
}

/// How a task came to be queued.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Origin {
    /// The data settings screen's Confirm of a plan.
    #[default]
    Confirm,
    /// The daily fetch.
    Daily,
    /// The data settings screen's resume of a `FAILED` task.
    Resume,
}

/// How far a task has come: `done` of `total` steps (J-Quants: the sessions of the period,
/// known once its calendar is published; 日本銀行: one response per calendar year). `total` 0 means not yet known.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Progress {
    pub done: u32,
    pub total: u32,
    /// While a request answered 429 waits to be sent again (J-Quants); absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit_wait: Option<RateLimitWait>,
    /// The part of the task's period that a J-Quants task fetches, when the subscription's
    /// days made it narrower than the period (data.md §2.1); kept after the task ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrowed: Option<Narrowed>,
}

impl Progress {
    /// `done` of `total` steps, not waiting.
    pub fn steps(done: u32, total: u32) -> Progress {
        Progress {
            done,
            total,
            rate_limit_wait: None,
            narrowed: None,
        }
    }
}

/// The days a J-Quants task fetches of its period, and, when the days skipped before them
/// would leave a hole after the fetched days of the Data Plane, the weekdays of that hole
/// (the task then fails with `JQUANTS_PERIOD_GAP` before fetching any day).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Narrowed {
    pub from: Date,
    pub to: Date,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<Gap>,
}

/// The first and last weekday of a hole.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Gap {
    pub from: Date,
    pub to: Date,
}

/// The wait before the `retry`-th of at most `retries` re-sends of a request answered 429.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct RateLimitWait {
    pub retry: u32,
    pub retries: u32,
    pub seconds: u64,
}

/// One fetch of `source` for the observation days `from..=to`.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Task {
    pub id: u64,
    pub source: Source,
    pub from: Date,
    pub to: Date,
    pub state: State,
    /// Why a `FAILED` task failed: `INTERRUPTED`, `WORKER_LOST` or the fetch's error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default)]
    pub origin: Origin,
    #[serde(default)]
    pub progress: Progress,
    /// The last day up to which every session of the period is published; a resume starts on
    /// the day after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_through: Option<Date>,
    /// The screen asked a `RUNNING` task to stop; the Worker stops it at the next step.
    #[serde(default)]
    pub cancel_requested: bool,
    /// The task that resumed this `FAILED` one; a task is resumed at most once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_by: Option<u64>,
    /// How many automatic retries of a daily task came before this one (0 for the daily
    /// fetch's own task).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attempt: u32,
    /// When a `FAILED` daily task is retried automatically, as `YYYY-MM-DDTHH:MM:SSZ`; absent
    /// when it is not (a retry of another kind, or the retries are used up).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<String>,
    #[serde(default)]
    pub queued_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The waits before the retries of a failed daily task, in minutes: the first retry waits
/// the first, and so on; after the last, the task stays `FAILED` (data.md §1.1).
pub const RETRY_MINUTES: [i64; 4] = [5, 15, 30, 60];

/// Whether a failure of a fetch (its fixed error code) is one that a later try can end: the
/// server's 5xx, a 429 that outlasted the re-sends, and no response read (a timeout, no
/// connection). A refusal (401, 403, the credential, a response that does not fit) is not.
pub fn retryable(reason: &str) -> bool {
    let Some((_, what)) = reason.split_once('_') else {
        return false;
    };
    what == "NETWORK_ERROR"
        || what == "HTTP_429"
        || what
            .strip_prefix("HTTP_5")
            .is_some_and(|rest| rest.len() == 2 && rest.bytes().all(|b| b.is_ascii_digit()))
}

/// Why the screen's cancel or resume of a task was refused.
#[derive(PartialEq, Eq, Debug)]
pub enum Refusal {
    NotFound,
    /// Cancel: the task has ended. Resume: the task is not `FAILED`, was resumed already, or is
    /// of a retired source.
    State,
}

#[derive(Default, Serialize, Deserialize)]
struct QueueFile {
    tasks: Vec<Task>,
}

/// The number of tasks in each state that `status` shows.
#[derive(Default, PartialEq, Eq, Debug)]
pub struct Counts {
    pub queued: usize,
    pub running: usize,
    pub failed: usize,
}

pub struct Queue {
    dir: PathBuf,
}

impl Queue {
    pub fn new(data_root: &Path) -> Queue {
        Queue {
            dir: data_root.to_owned(),
        }
    }

    fn path(&self) -> PathBuf {
        self.dir.join("queue.json")
    }

    /// The file the queue is locked by (tests).
    #[cfg(test)]
    pub(crate) fn lock_path(&self) -> PathBuf {
        self.dir.join("queue.lock")
    }

    fn load(&self) -> Result<QueueFile> {
        let path = self.path();
        match qrp_data::fsys::read_replaced(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| Error::Op(format!("{} is malformed: {error}", path.display()))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(QueueFile::default()),
            Err(error) => Err(Error::Io(format!("read {}", path.display()), error)),
        }
    }

    /// Runs `change` on the tasks under `queue.lock` and saves them.
    fn update<T>(&self, change: impl FnOnce(&mut Vec<Task>) -> T) -> Result<T> {
        let lock_path = self.dir.join("queue.lock");
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .context(|| format!("open {}", lock_path.display()))?;
        lock.lock()
            .context(|| format!("lock {}", lock_path.display()))?;
        let mut file = self.load()?;
        let value = change(&mut file.tasks);
        let path = self.path();
        let bytes = serde_json::to_vec_pretty(&file)
            .map_err(|error| Error::Op(format!("encode {}: {error}", path.display())))?;
        replace_file(&path, &bytes, 0o666)?;
        Ok(value)
    }

    /// Adds a `QUEUED` task and returns it.
    pub fn enqueue(&self, source: Source, from: Date, to: Date, origin: Origin) -> Result<Task> {
        self.update(|tasks| push(tasks, source, from, to, origin))
    }

    /// Every task, oldest first.
    pub fn tasks(&self) -> Result<Vec<Task>> {
        Ok(self.load()?.tasks)
    }

    /// Whether a task of `source` is `QUEUED` or `RUNNING`.
    pub fn active(&self, source: Source) -> Result<bool> {
        Ok(self
            .load()?
            .tasks
            .iter()
            .any(|t| t.source == source && matches!(t.state, State::Queued | State::Running)))
    }

    /// The screen's cancel: a `QUEUED` task becomes `FAILED` (`INTERRUPTED`) at once; a
    /// `RUNNING` one is asked to stop, and the Worker makes it `FAILED` (`INTERRUPTED`) at its
    /// next step.
    pub fn cancel(&self, id: u64) -> Result<Result<Task, Refusal>> {
        self.update(|tasks| {
            let Some(task) = tasks.iter_mut().find(|t| t.id == id) else {
                return Err(Refusal::NotFound);
            };
            match task.state {
                State::Queued => {
                    task.state = State::Failed;
                    task.reason = Some(INTERRUPTED.to_owned());
                    task.finished_at = Some(clock::now_utc());
                }
                State::Running => task.cancel_requested = true,
                State::Completed | State::Failed => return Err(Refusal::State),
            }
            Ok(task.clone())
        })
    }

    /// The screen's resume of a `FAILED` task: queues a task of the same source for the rest
    /// of its period, from the day after its `completed_through`.
    pub fn resume(&self, id: u64) -> Result<Result<Task, Refusal>> {
        self.update(|tasks| {
            let Some(task) = tasks.iter().find(|t| t.id == id) else {
                return Err(Refusal::NotFound);
            };
            if task.state != State::Failed
                || task.resumed_by.is_some()
                || task.source == Source::Fred
            {
                return Err(Refusal::State);
            }
            let from = task.completed_through.map_or(task.from, Date::next);
            let (source, to) = (task.source, task.to);
            let resumed = push(tasks, source, from.min(to), to, Origin::Resume);
            if let Some(task) = tasks.iter_mut().find(|t| t.id == id) {
                task.resumed_by = Some(resumed.id);
            }
            Ok(resumed)
        })
    }

    /// Records the progress of a `RUNNING` task and returns whether the screen asked it to
    /// stop.
    pub fn report(
        &self,
        id: u64,
        progress: Progress,
        completed_through: Option<Date>,
    ) -> Result<bool> {
        self.update(|tasks| {
            let Some(task) = tasks
                .iter_mut()
                .find(|t| t.id == id && t.state == State::Running)
            else {
                return false;
            };
            task.progress = progress;
            task.completed_through = completed_through.or(task.completed_through);
            task.cancel_requested
        })
    }

    pub fn counts(&self) -> Result<Counts> {
        let mut counts = Counts::default();
        for task in self.load()?.tasks {
            match task.state {
                State::Queued => counts.queued += 1,
                State::Running => counts.running += 1,
                State::Failed => counts.failed += 1,
                State::Completed => {}
            }
        }
        Ok(counts)
    }

    /// Marks the oldest `QUEUED` task `RUNNING` and returns it.
    pub fn claim(&self) -> Result<Option<Task>> {
        self.update(|tasks| {
            let task = tasks.iter_mut().find(|t| t.state == State::Queued)?;
            task.state = State::Running;
            Some(task.clone())
        })
    }

    /// Ends a `RUNNING` task: `COMPLETED` for `Ok`, `FAILED` with the reason for `Err`.
    pub fn finish(&self, id: u64, outcome: Result<(), String>) -> Result<()> {
        self.update(|tasks| {
            if let Some(task) = tasks
                .iter_mut()
                .find(|t| t.id == id && t.state == State::Running)
            {
                task.finished_at = Some(clock::now_utc());
                // An ended task waits for nothing.
                task.progress.rate_limit_wait = None;
                match outcome {
                    Ok(()) => task.state = State::Completed,
                    Err(reason) => {
                        task.state = State::Failed;
                        if task.origin == Origin::Daily
                            && retryable(&reason)
                            && let Some(minutes) = RETRY_MINUTES.get(task.attempt as usize)
                        {
                            task.retry_at =
                                Some(clock::utc_timestamp(clock::now_secs() + minutes * 60));
                        }
                        task.reason = Some(reason);
                    }
                }
            }
        })
    }

    /// Whether a `FAILED` daily task of `source` waits for its automatic retry.
    pub fn retry_pending(&self, source: Source) -> Result<bool> {
        Ok(self.load()?.tasks.iter().any(|t| {
            t.source == source
                && t.state == State::Failed
                && t.retry_at.is_some()
                && t.resumed_by.is_none()
        }))
    }

    /// Queues the retry of every `FAILED` daily task whose `retry_at` has come at `now` (seconds
    /// since the epoch) and that nothing resumed: a task of the same source for the rest of its
    /// period, from the day after its `completed_through`, of origin `Daily` and the next
    /// `attempt`. Returns the tasks queued.
    pub fn retry_due(&self, now: i64) -> Result<Vec<Task>> {
        self.update(|tasks| {
            let due: Vec<u64> = tasks
                .iter()
                .filter(|t| {
                    t.state == State::Failed
                        && t.resumed_by.is_none()
                        && t.retry_at
                            .as_deref()
                            .and_then(clock::parse_utc_timestamp)
                            .is_some_and(|at| at <= now)
                })
                .map(|t| t.id)
                .collect();
            let mut queued = Vec::new();
            for id in due {
                let Some(task) = tasks.iter().find(|t| t.id == id).cloned() else {
                    continue;
                };
                let from = task.completed_through.map_or(task.from, Date::next);
                push(
                    tasks,
                    task.source,
                    from.min(task.to),
                    task.to,
                    Origin::Daily,
                );
                let retry = tasks.last_mut().expect("the task just pushed");
                retry.attempt = task.attempt + 1;
                let retry = retry.clone();
                if let Some(failed) = tasks.iter_mut().find(|t| t.id == id) {
                    failed.resumed_by = Some(retry.id);
                }
                queued.push(retry);
            }
            queued
        })
    }

    /// Marks every `RUNNING` task `FAILED` with `reason` and returns how many there were.
    /// Called only while no Service (and so no Worker) runs.
    pub fn fail_running(&self, reason: &str) -> Result<usize> {
        if !self.path().exists() {
            return Ok(0);
        }
        self.update(|tasks| {
            let mut count = 0;
            for task in tasks.iter_mut().filter(|t| t.state == State::Running) {
                task.state = State::Failed;
                task.reason = Some(reason.to_owned());
                task.finished_at = Some(clock::now_utc());
                task.progress.rate_limit_wait = None;
                count += 1;
            }
            count
        })
    }
}

fn push(tasks: &mut Vec<Task>, source: Source, from: Date, to: Date, origin: Origin) -> Task {
    let task = Task {
        id: tasks.iter().map(|t| t.id).max().unwrap_or(0) + 1,
        source,
        from,
        to,
        state: State::Queued,
        reason: None,
        origin,
        progress: Progress::default(),
        completed_through: None,
        cancel_requested: false,
        resumed_by: None,
        attempt: 0,
        retry_at: None,
        queued_at: clock::now_utc(),
        finished_at: None,
    };
    tasks.push(task.clone());
    task
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    #[test]
    fn only_a_server_side_or_no_response_failure_is_retryable() {
        for reason in [
            "JQUANTS_HTTP_500",
            "JQUANTS_HTTP_503",
            "JQUANTS_HTTP_599",
            "JQUANTS_NETWORK_ERROR",
            "JQUANTS_HTTP_429",
            "BOJ_HTTP_502",
            "BOJ_NETWORK_ERROR",
        ] {
            assert!(retryable(reason), "{reason}");
        }
        for reason in [
            "JQUANTS_HTTP_401",
            "JQUANTS_HTTP_403",
            "JQUANTS_HTTP_400",
            "JQUANTS_HTTP_5000",
            "JQUANTS_CREDENTIAL_MISSING",
            "JQUANTS_INVALID_RESPONSE",
            "JQUANTS_DAILY_NOT_AVAILABLE",
            INTERRUPTED,
            WORKER_LOST,
            "",
        ] {
            assert!(!retryable(reason), "{reason}");
        }
    }

    #[test]
    fn a_failed_daily_task_is_retried_from_where_it_stopped_after_5_15_30_60_minutes() {
        let dir = tempfile::tempdir().unwrap();
        let queue = Queue::new(dir.path());
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-04"),
                day("2024-01-09"),
                Origin::Daily,
            )
            .unwrap();
        for (attempt, minutes) in RETRY_MINUTES.into_iter().enumerate() {
            let task = queue.claim().unwrap().unwrap();
            assert_eq!(task.attempt as usize, attempt);
            // The first sessions were published before the failure.
            queue
                .report(task.id, Progress::steps(1, 4), Some(day("2024-01-05")))
                .unwrap();
            let now = clock::now_secs();
            queue
                .finish(task.id, Err("JQUANTS_HTTP_503".into()))
                .unwrap();
            let failed = queue.tasks().unwrap().pop().unwrap();
            let at = clock::parse_utc_timestamp(failed.retry_at.as_deref().unwrap()).unwrap();
            assert!(
                (at - now - minutes * 60).abs() <= 5,
                "attempt {attempt}: {at} {now}"
            );
            assert!(queue.retry_pending(Source::Jquants).unwrap());
            assert!(!queue.retry_pending(Source::Boj).unwrap());
            // Not before its time.
            assert!(queue.retry_due(at - 1).unwrap().is_empty());
            let queued = queue.retry_due(at).unwrap();
            assert_eq!(queued.len(), 1);
            assert_eq!(
                (
                    queued[0].from,
                    queued[0].to,
                    queued[0].origin,
                    queued[0].attempt
                ),
                (
                    day("2024-01-06"),
                    day("2024-01-09"),
                    Origin::Daily,
                    attempt as u32 + 1
                )
            );
            assert!(!queue.retry_pending(Source::Jquants).unwrap());
            // Only once.
            assert!(queue.retry_due(at + 3600).unwrap().is_empty());
            // The next retry continues from the day after the one published so far.
            let failed = queue.tasks().unwrap().into_iter().rev().nth(1).unwrap();
            assert_eq!(failed.resumed_by, Some(queued[0].id));
        }
        // The retries are used up: the last failure stays failed and waits for nothing.
        let task = queue.claim().unwrap().unwrap();
        assert_eq!(task.attempt, 4);
        queue
            .finish(task.id, Err("JQUANTS_HTTP_503".into()))
            .unwrap();
        assert_eq!(queue.tasks().unwrap().pop().unwrap().retry_at, None);
        assert!(!queue.retry_pending(Source::Jquants).unwrap());
    }

    #[test]
    fn a_refusal_or_a_task_of_another_origin_is_not_retried() {
        let dir = tempfile::tempdir().unwrap();
        let queue = Queue::new(dir.path());
        for (origin, reason) in [
            (Origin::Daily, "JQUANTS_HTTP_401"),
            (Origin::Daily, "JQUANTS_HTTP_403"),
            (Origin::Daily, "JQUANTS_CREDENTIAL_MISSING"),
            (Origin::Daily, "JQUANTS_INVALID_RESPONSE"),
            (Origin::Confirm, "JQUANTS_HTTP_503"),
            (Origin::Resume, "JQUANTS_HTTP_503"),
        ] {
            queue
                .enqueue(
                    Source::Jquants,
                    day("2024-01-04"),
                    day("2024-01-05"),
                    origin,
                )
                .unwrap();
            let task = queue.claim().unwrap().unwrap();
            queue.finish(task.id, Err(reason.into())).unwrap();
        }
        assert!(queue.tasks().unwrap().iter().all(|t| t.retry_at.is_none()));
        assert!(!queue.retry_pending(Source::Jquants).unwrap());
        assert!(queue.retry_due(i64::MAX / 2).unwrap().is_empty());
    }

    #[test]
    fn tasks_move_through_the_states_and_running_ones_fail_with_a_reason() {
        let dir = tempfile::tempdir().unwrap();
        let queue = Queue::new(dir.path());
        assert_eq!(queue.counts().unwrap(), Counts::default());
        assert_eq!(queue.fail_running(INTERRUPTED).unwrap(), 0);
        assert!(!dir.path().join("queue.json").exists());

        let a = queue
            .enqueue(
                Source::Jquants,
                day("2024-01-04"),
                day("2024-01-05"),
                Origin::Confirm,
            )
            .unwrap()
            .id;
        let b = queue
            .enqueue(
                Source::Boj,
                day("2024-01-04"),
                day("2024-01-05"),
                Origin::Confirm,
            )
            .unwrap()
            .id;
        let c = queue
            .enqueue(
                Source::Boj,
                day("2024-01-04"),
                day("2024-01-05"),
                Origin::Confirm,
            )
            .unwrap()
            .id;
        assert_eq!(queue.claim().unwrap().unwrap().id, a);
        queue.finish(a, Ok(())).unwrap();
        assert_eq!(queue.claim().unwrap().unwrap().id, b);
        assert_eq!(
            queue.counts().unwrap(),
            Counts {
                queued: 1,
                running: 1,
                failed: 0
            }
        );
        assert_eq!(queue.fail_running(INTERRUPTED).unwrap(), 1);
        // A finished task is not changed by a late finish.
        queue.finish(b, Ok(())).unwrap();
        assert_eq!(queue.claim().unwrap().unwrap().id, c);
        queue.finish(c, Err("BOJ_HTTP_429".into())).unwrap();
        assert_eq!(queue.claim().unwrap(), None);

        let tasks = queue.tasks().unwrap();
        let states: Vec<(State, Option<&str>)> = tasks
            .iter()
            .map(|t| (t.state, t.reason.as_deref()))
            .collect();
        assert_eq!(
            states,
            [
                (State::Completed, None),
                (State::Failed, Some(INTERRUPTED)),
                (State::Failed, Some("BOJ_HTTP_429")),
            ]
        );
        assert_eq!(
            queue.counts().unwrap(),
            Counts {
                queued: 0,
                running: 0,
                failed: 2
            }
        );
    }
}
