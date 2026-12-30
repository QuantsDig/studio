//! Taking in the series a provider declares once a day, by itself (旧番号 1502 G4, the user's
//! permission 2026-12-26 「自動の取り込みも可」, through the coordinator): while
//! `<home>/provider-data-follow` names a provider and a dataset on a line
//! (`my_series_provider alt.d1`), the Service takes that dataset in once a day, after the
//! hour of the line `at <hour>` (JST, 20 when absent), the way a person takes it in by the
//! screen (`POST /api/providers/{name}/data` with `fetch`): the same call, the same checks, the
//! rows readable from the time they were received (data.md 4.23). Nothing is ordered and no
//! price is read.
//!
//! - The file is the person's permission, as `fx-follow` is (fx_follow.rs): absent means off
//!   and nothing is fetched by itself; a line that is not a provider and a dataset (or an
//!   `at` line that is not an hour) stops the Service from starting, so a typo is not
//!   mistaken for off. Writing it is the `human_confirmed` of every fetch it makes.
//! - A dataset is taken in only when its first intake was done by hand to the end
//!   (`caught_up` in the plan the hub gives), and the terms the dataset asks to be confirmed
//!   were confirmed by hand then (the fetch refuses otherwise: the line is logged and not
//!   retried that day). The first intake reads the past, which a person looks at.
//! - A fetch that failed for a reason that may pass (the provider was down, a rate limit, the
//!   connection) is asked again after 5, 15, 30 and then every 60 minutes until 3 JST of the
//!   next morning; a refusal (the terms, the declaration, the Data Plane) is not.
//! - A Service that was off at the hour takes the dataset in when it starts, if the hour has
//!   passed that day. A Service started again after it did that day takes it in again once
//!   (the rows it already has are not added again, 旧番号 1793: nothing is stored twice).
//! - One log line `provider_data_follow` per dataset and attempt: the status, the batches and
//!   the rows, never a value.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use qrp_data::Date;
use serde_json::{Value, json};

/// The file's name in the home.
pub const FILE: &str = "provider-data-follow";

/// The hour (JST) of the day from which the datasets are taken in, when the file does not say.
pub const AT_HOUR: u32 = 20;

/// The hour (JST) until which a day's intake is asked again (the next calendar day's
/// morning hours still belong to the day before).
const LAST_HOUR: u32 = 3;

/// The most batches of one dataset in one attempt.
const MAX_BATCHES: usize = 60;

/// The waits (seconds) before the next attempt after a failure that may pass.
const RETRY_WAITS: [i64; 4] = [300, 900, 1_800, 3_600];

/// What the file names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Follow {
    /// The hour (JST) from which each day's intake is made.
    pub at: u32,
    /// `(provider, dataset id)` in the order written.
    pub datasets: Vec<(String, String)>,
}

impl Follow {
    /// The lines of the file: `<provider> <dataset id>`, `at <hour>` once, blank lines and
    /// `#` comments left out.
    pub fn parse(text: &str) -> Result<Follow, String> {
        let mut follow = Follow {
            at: AT_HOUR,
            datasets: Vec::new(),
        };
        let mut at_seen = false;
        for (number, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or_default();
            let words: Vec<&str> = line.split_whitespace().collect();
            let wrong = |what: &str| format!("line {}: {what}", number + 1);
            match words.as_slice() {
                [] => {}
                ["at", hour] => {
                    if std::mem::replace(&mut at_seen, true) {
                        return Err(wrong("`at` is written once"));
                    }
                    follow.at = hour
                        .parse::<u32>()
                        .ok()
                        .filter(|hour| (LAST_HOUR..24).contains(hour))
                        .ok_or_else(|| wrong("`at` takes an hour from 3 to 23 (JST)"))?;
                }
                [provider, dataset] => {
                    let name = |word: &str, most: usize| {
                        !word.is_empty()
                            && word.len() <= most
                            && word
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
                    };
                    if !name(provider, 64) || !name(dataset, 100) {
                        return Err(wrong(
                            "a provider and a dataset id of letters, digits, `.`, `_` and `-`",
                        ));
                    }
                    let pair = ((*provider).to_owned(), (*dataset).to_owned());
                    if follow.datasets.contains(&pair) {
                        return Err(wrong("the dataset is named twice"));
                    }
                    follow.datasets.push(pair);
                }
                _ => return Err(wrong("write `<provider> <dataset id>` or `at <hour>`")),
            }
        }
        Ok(follow)
    }

    /// For the line the Service writes when it starts.
    pub fn describe(&self) -> String {
        let names: Vec<String> = self
            .datasets
            .iter()
            .map(|(provider, dataset)| format!("{provider} {dataset}"))
            .collect();
        format!("from {:02}:00 JST: {}", self.at, names.join(", "))
    }
}

/// How an attempt of one dataset ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Taken in to the end: the batches and the rows stored.
    Done { batches: usize, rows: u64 },
    /// Not taken in, and not a failure: the first intake was not done by hand to the end.
    NotCaughtUp,
    /// Refused for a reason that does not pass by itself (the terms, the declaration).
    Refused { status: u16, code: String },
    /// Failed for a reason that may pass: asked again later that day.
    Failed { status: u16, code: String },
}

/// One call of the hub for the dataset `(provider, dataset id)`: with `fetch` one batch, without
/// it the plan. `(status, body)`.
pub type Call<'a> = &'a dyn Fn(&str, &str, bool) -> (u16, Value);

fn code_of(answer: &Value) -> String {
    answer["error"]["code"]
        .as_str()
        .unwrap_or("UNKNOWN")
        .to_owned()
}

/// Whether an answer is one that may pass by itself: the provider or the connection failed
/// (5xx), too many calls (429), the answer did not come, or the provider is not connected
/// just now (`PROVIDER_NOT_READY`, the connection is made again by the Service).
fn may_pass(status: u16, code: &str) -> bool {
    status == 429 || status >= 500 || status == 0 || code == "PROVIDER_NOT_READY"
}

/// One attempt of one dataset: the plan (the first intake must have reached the end), then
/// batches until the provider says it is done.
pub fn attempt(call: Call<'_>, provider: &str, dataset: &str) -> Outcome {
    let judged = |status: u16, answer: &Value| {
        let code = code_of(answer);
        if may_pass(status, &code) {
            Outcome::Failed { status, code }
        } else {
            Outcome::Refused { status, code }
        }
    };
    let (status, plan) = call(provider, dataset, false);
    if status != 200 {
        return judged(status, &plan);
    }
    if plan["caught_up"] != Value::Bool(true) {
        return Outcome::NotCaughtUp;
    }
    let (mut batches, mut rows) = (0, 0);
    while batches < MAX_BATCHES {
        let (status, answer) = call(provider, dataset, true);
        if status != 200 {
            return judged(status, &answer);
        }
        batches += 1;
        rows += answer["rows"].as_u64().unwrap_or(0);
        if answer["done"] == Value::Bool(true) {
            return Outcome::Done { batches, rows };
        }
    }
    // Not done after so many batches: the rest is for the next attempt.
    Outcome::Failed {
        status: 200,
        code: "NOT_DONE".to_owned(),
    }
}

/// What the rounds know of each dataset: the day it was taken in, and when it is tried again.
#[derive(Default)]
pub struct Schedule {
    /// The JST day each dataset was last taken in, or found not to be taken in (a refusal, or
    /// a first intake not done): not asked again that day.
    settled: BTreeMap<(String, String), Date>,
    /// The failures of the day: how many, and the second (UTC) of the next attempt.
    failed: BTreeMap<(String, String), (usize, i64)>,
}

impl Schedule {
    /// `today` is the day of the intake the instant belongs to: the hours from midnight to
    /// [`LAST_HOUR`] still belong to the day before, so a failure of the evening is asked
    /// again after midnight, and nothing is asked between [`LAST_HOUR`] and `at`.
    fn due(&self, key: &(String, String), today: Date, hour: u32, at: u32, now: i64) -> bool {
        if (LAST_HOUR..at).contains(&hour) || self.settled.get(key) == Some(&today) {
            return false;
        }
        self.failed.get(key).is_none_or(|(_, next)| now >= *next)
    }
}

/// The attempts due at `now` (seconds since the epoch): every dataset of the file not yet taken
/// in today, from the hour of the file on, one after another. `log` gets one line per attempt.
pub fn tick(
    follow: &Follow,
    schedule: &mut Schedule,
    now: i64,
    call: Call<'_>,
    log: &dyn Fn(Value),
) -> Vec<((String, String), Outcome)> {
    let (calendar, hour) = crate::clock::jst_day_hour(now);
    let today = if hour < LAST_HOUR {
        Date(calendar.0 - 1)
    } else {
        calendar
    };
    let mut done = Vec::new();
    for key in &follow.datasets {
        if !schedule.due(key, today, hour, follow.at, now) {
            continue;
        }
        let started = std::time::Instant::now();
        let outcome = attempt(call, &key.0, &key.1);
        let (state, status, code, batches, rows) = match &outcome {
            Outcome::Done { batches, rows } => ("done", 200, Value::Null, *batches, *rows),
            Outcome::NotCaughtUp => ("not_caught_up", 200, Value::Null, 0, 0),
            Outcome::Refused { status, code } => ("refused", *status, json!(code), 0, 0),
            Outcome::Failed { status, code } => ("failed", *status, json!(code), 0, 0),
        };
        log(
            json!({"event": "provider_data_follow", "provider": key.0, "dataset": key.1,
            "state": state, "status": status, "code": code, "batches": batches, "rows": rows,
            "elapsed_ms": started.elapsed().as_millis() as u64}),
        );
        match &outcome {
            Outcome::Failed { .. } => {
                let tried = schedule.failed.get(key).map_or(0, |(tried, _)| *tried);
                let wait = RETRY_WAITS[tried.min(RETRY_WAITS.len() - 1)];
                schedule.failed.insert(key.clone(), (tried + 1, now + wait));
            }
            _ => {
                schedule.failed.remove(key);
                schedule.settled.insert(key.clone(), today);
            }
        }
        done.push((key.clone(), outcome));
    }
    schedule.failed.retain(|_, (_, next)| *next > now - 86_400);
    done
}

/// Starts the rounds when the file names a dataset; without the file (or with no line in it)
/// nothing is started and nothing is fetched by itself, in every build. Whether it started.
pub fn start(follow: Option<Follow>, app: Arc<crate::api::App>) -> bool {
    match follow {
        Some(follow) if runs(&Some(follow.clone())) => {
            spawn(follow, app);
            true
        }
        _ => false,
    }
}

/// Whether the rounds run for what the file gave: only when it names a dataset.
pub fn runs(follow: &Option<Follow>) -> bool {
    follow
        .as_ref()
        .is_some_and(|follow| !follow.datasets.is_empty())
}

/// Runs the rounds on a thread of their own for as long as the Service runs: every half minute
/// it looks whether an intake is due.
fn spawn(follow: Follow, app: Arc<crate::api::App>) {
    let spawned = std::thread::Builder::new()
        .name(FILE.into())
        .spawn(move || {
            let mut schedule = Schedule::default();
            loop {
                let now = crate::clock::now_secs();
                tick(
                    &follow,
                    &mut schedule,
                    now,
                    &|provider, dataset, fetch| app.follow_data(provider, dataset, fetch),
                    &|line| eprintln!("{line}"),
                );
                std::thread::sleep(Duration::from_secs(30));
            }
        });
    if let Err(error) = spawned {
        eprintln!("qrp service: the daily intake of the series not started: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn the_file_is_read_line_by_line_and_a_typo_is_not_taken_for_off() {
        let follow =
            Follow::parse("# mine\nmy-series alt.d1  # daily\n\nat 21\nother x_1\n").unwrap();
        assert_eq!(follow.at, 21);
        assert_eq!(
            follow.datasets,
            [
                ("my-series".to_owned(), "alt.d1".to_owned()),
                ("other".to_owned(), "x_1".to_owned())
            ]
        );
        assert_eq!(Follow::parse("").unwrap().datasets, []);
        assert_eq!(Follow::parse("a b").unwrap().at, AT_HOUR);
        for wrong in [
            "onlyone",
            "a b c",
            "at 24",
            "at 2",
            "at x",
            "at 20\nat 21",
            "a b\na b",
            "a/b c",
        ] {
            assert!(Follow::parse(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn without_the_file_or_a_line_in_it_nothing_runs_in_any_build() {
        assert!(!runs(&None));
        assert!(!runs(&Some(
            Follow::parse("# nothing yet\nat 21\n").unwrap()
        )));
        assert!(runs(&Some(Follow::parse("a b\n").unwrap())));
    }

    /// 2026-12-26 `hour`:`minute` JST as seconds since the epoch.
    fn jst(hour: i64, minute: i64) -> i64 {
        let day = Date::parse("2026-12-26").unwrap().0 as i64;
        day * 86_400 + hour * 3_600 + minute * 60 - 9 * 3_600
    }

    fn follow() -> Follow {
        Follow::parse("p d1\n").unwrap()
    }

    /// A hub that answers the plan and `batches` batches, then done; or fails with `status`.
    fn hub(
        caught_up: bool,
        status: u16,
        batches: usize,
        calls: &RefCell<Vec<bool>>,
    ) -> impl Fn(&str, &str, bool) -> (u16, Value) + '_ {
        let left = RefCell::new(batches);
        move |_, _, fetch| {
            calls.borrow_mut().push(fetch);
            if status != 200 {
                return (status, json!({"error": {"code": "BOOM"}}));
            }
            if !fetch {
                return (200, json!({"caught_up": caught_up}));
            }
            let mut left = left.borrow_mut();
            *left -= 1;
            (200, json!({"rows": 2, "done": *left == 0}))
        }
    }

    #[test]
    fn a_dataset_is_taken_in_once_a_day_after_the_hour_and_not_before() {
        let (follow, mut schedule) = (follow(), Schedule::default());
        let calls = RefCell::new(Vec::new());
        let call = hub(true, 200, 3, &calls);
        let lines = RefCell::new(Vec::new());
        let log = |line: Value| lines.borrow_mut().push(line);
        // Before 20:00 nothing is asked of the provider.
        assert!(tick(&follow, &mut schedule, jst(19, 59), &call, &log).is_empty());
        assert!(calls.borrow().is_empty());
        let done = tick(&follow, &mut schedule, jst(20, 0), &call, &log);
        assert_eq!(
            done[0].1,
            Outcome::Done {
                batches: 3,
                rows: 6
            }
        );
        assert_eq!(*calls.borrow(), [false, true, true, true]);
        // The rest of the day: nothing more. The next day: again.
        assert!(tick(&follow, &mut schedule, jst(23, 30), &call, &log).is_empty());
        assert_eq!(calls.borrow().len(), 4);
        let next = tick(
            &follow,
            &mut schedule,
            jst(20, 5) + 86_400,
            &hub(true, 200, 1, &calls),
            &log,
        );
        assert_eq!(next.len(), 1);
        // One line a dataset and attempt, with no value in it.
        let lines = lines.borrow();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["state"], "done");
        assert_eq!(lines[0]["rows"], 6);
    }

    #[test]
    fn a_first_intake_not_done_by_hand_is_left_and_a_refusal_is_not_asked_again_that_day() {
        let (follow, mut schedule) = (follow(), Schedule::default());
        let calls = RefCell::new(Vec::new());
        let log = |_: Value| {};
        let done = tick(
            &follow,
            &mut schedule,
            jst(20, 0),
            &hub(false, 200, 1, &calls),
            &log,
        );
        assert_eq!(done[0].1, Outcome::NotCaughtUp);
        // Only the plan was asked; the day is settled.
        assert_eq!(*calls.borrow(), [false]);
        assert!(
            tick(
                &follow,
                &mut schedule,
                jst(21, 0),
                &hub(true, 200, 1, &calls),
                &log
            )
            .is_empty()
        );
        // A refusal (the terms were not confirmed by hand) is settled for the day too.
        let mut schedule = Schedule::default();
        let done = tick(
            &follow,
            &mut schedule,
            jst(20, 0),
            &hub(true, 409, 1, &calls),
            &log,
        );
        assert!(
            matches!(done[0].1, Outcome::Refused { status: 409, .. }),
            "{done:?}"
        );
        assert!(
            tick(
                &follow,
                &mut schedule,
                jst(20, 10),
                &hub(true, 200, 1, &calls),
                &log
            )
            .is_empty()
        );
    }

    #[test]
    fn a_failure_that_may_pass_is_asked_again_after_5_15_30_and_then_60_minutes() {
        let (follow, mut schedule) = (follow(), Schedule::default());
        let calls = RefCell::new(Vec::new());
        let log = |_: Value| {};
        let down = hub(true, 503, 1, &calls);
        // A provider not connected just now is waited for too; a refusal is not.
        assert!(may_pass(409, "PROVIDER_NOT_READY"));
        assert!(!may_pass(409, "PROVIDER_NOT_APPROVED"));
        let mut tried_at = Vec::new();
        for minute in 0..=300 {
            let now = jst(20, 0) + minute * 60;
            if !tick(&follow, &mut schedule, now, &down, &log).is_empty() {
                tried_at.push(minute);
            }
        }
        // 0, +5, +15, +30, +60, +60, +60 ...
        assert_eq!(tried_at, [0, 5, 20, 50, 110, 170, 230, 290]);
        // When the provider is back it is taken in and the day is settled.
        let back = tick(
            &follow,
            &mut schedule,
            jst(20, 0) + 350 * 60,
            &hub(true, 200, 1, &calls),
            &log,
        );
        assert_eq!(
            back[0].1,
            Outcome::Done {
                batches: 1,
                rows: 2
            }
        );
        assert!(tick(&follow, &mut schedule, jst(20, 0) + 420 * 60, &down, &log).is_empty());
    }
}
