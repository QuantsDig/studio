//! The Worker (docs/spec/runtime.md §2): a thread of the Service that runs the Queue's tasks
//! one at a time, so writes to the Data Plane happen one at a time. Its liveness is the
//! Service's `run/service.lock`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use qrp_data::peak_rss::peak_rss_bytes;
use serde_json::json;

use crate::error::Result;
use crate::fetch::{self, Providers};
use crate::queue::{INTERRUPTED, Queue, Source};

/// How long the Worker waits before looking at an empty Queue again.
const POLL: Duration = Duration::from_secs(1);

/// Starts the Worker on the Queue of `data_root`. The daily batch's compute (the derived
/// store, the Paper Tradings, the report) is [`crate::compute`]'s, not the Worker's.
pub fn spawn(data_root: PathBuf, providers: Arc<Providers>) {
    thread::spawn(move || {
        seal_plain(&data_root);
        let queue = Queue::new(&data_root);
        loop {
            match run_next(&queue, &data_root, &providers) {
                Ok(true) => {}
                Ok(false) => thread::sleep(POLL),
                Err(error) => {
                    eprintln!("qrp worker: {error}");
                    thread::sleep(POLL);
                }
            }
        }
    });
}

/// The paid relations are kept sealed (docs/spec/data.md §4.14): a Data Plane that is plain
/// when the Service starts is sealed here, before the Worker's first task, so that nothing
/// else writes it meanwhile; readers go on reading the view they opened. Nothing is asked of
/// the source and no row changes. A Data Plane that cannot be sealed now (no key store, a
/// view of an earlier format) stays plain and is looked at again at the next start.
fn seal_plain(data_root: &Path) {
    let plane = qrp_data::DataPlane::new(data_root);
    if plane.sealed() {
        return;
    }
    // Said before it begins: a Service that ends meanwhile leaves this as its last word.
    eprintln!("qrp worker: sealing the paid relations of the Data Plane");
    let started = Instant::now();
    match plane.seal(true) {
        Ok(qrp_data::Publication::Published { view, .. }) => eprintln!(
            "qrp worker: sealed the paid relations of the Data Plane (view {view}, {} ms, peak {} MB)",
            started.elapsed().as_millis(),
            peak_rss_bytes().map_or(0, |bytes| bytes / 1_000_000)
        ),
        // Nothing is published yet: the first publish writes them sealed.
        Ok(qrp_data::Publication::Unchanged) => {
            eprintln!("qrp worker: nothing is published, so nothing was sealed")
        }
        Err(error) => eprintln!("qrp worker: the Data Plane stays plain: {error}"),
    }
}

/// Runs the oldest `QUEUED` task to its end. Returns whether there was one. After each step
/// the task's progress is recorded, and a task the screen asked to stop ends `FAILED`
/// (`INTERRUPTED`).
pub fn run_next(queue: &Queue, data_root: &Path, providers: &Providers) -> Result<bool> {
    let Some(task) = queue.claim()? else {
        return Ok(false);
    };
    let started = Instant::now();
    let mut report =
        |progress, completed_through| match queue.report(task.id, progress, completed_through) {
            Ok(false) => Ok(()),
            Ok(true) => Err(INTERRUPTED.to_owned()),
            // The fetch goes on; the next report or the finish records the state again.
            Err(error) => {
                eprintln!("qrp worker: {error}");
                Ok(())
            }
        };
    let outcome = fetch::run(
        data_root,
        providers.of(task.source),
        task.source,
        task.from,
        task.to,
        &mut report,
    );
    eprintln!(
        "{}",
        json!({
            "event": "task",
            "id": task.id,
            "source": task.source,
            "from": task.from,
            "to": task.to,
            "reason": outcome.as_ref().err(),
            "elapsed_ms": started.elapsed().as_millis() as u64,
            "peak_rss_bytes": peak_rss_bytes().ok(),
        })
    );
    let fetched = outcome.is_ok();
    // What was fetched is in the Data Plane whether or not the queue can be written now: the demo's follow-up does not wait for it.
    if fetched && task.source == Source::Jquants {
        crate::demo::finish_after_fetch(data_root);
    }
    record(queue, task.id, &outcome, FINISH_TRIES, FINISH_WAIT)?;
    Ok(true)
}

/// How many times, and how far apart, the end of a task is written to the queue before it is given up (a minute or so: the
/// queue's lock file could not be opened while the process was out of open files, as on 2026-12-31).
const FINISH_TRIES: u32 = 30;
#[cfg(not(test))]
const FINISH_WAIT: Duration = Duration::from_secs(2);
#[cfg(test)]
const FINISH_WAIT: Duration = Duration::from_millis(5);

/// Writes the end of the task `id` to the queue, again after `wait` while it cannot be written. A task whose end was not
/// written stays `RUNNING` (nothing takes it up again until the Service starts anew), so it is not given up at the first error.
fn record(
    queue: &Queue,
    id: u64,
    outcome: &std::result::Result<(), String>,
    tries: u32,
    wait: Duration,
) -> Result<()> {
    let mut attempt = 1;
    loop {
        match queue.finish(id, outcome.clone()) {
            Ok(()) => return Ok(()),
            Err(error) if attempt >= tries => return Err(error),
            Err(error) => {
                if attempt == 1 {
                    eprintln!(
                        "qrp worker: the end of task {id} is not written, again in {wait:?}: {error}"
                    );
                }
                thread::sleep(wait);
                attempt += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {

    /// The queue cannot be written when a task ends (its lock file cannot be opened, as when the process is out of open files): the
    /// end is written again, and the task is `COMPLETED`, not left `RUNNING`.
    #[test]
    fn the_end_of_a_task_is_written_again_while_the_queue_cannot_be_written() {
        let dir = tempfile::tempdir().unwrap();
        let queue = Queue::new(dir.path());
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-04"),
                day("2024-01-04"),
                Origin::Daily,
            )
            .unwrap();
        let task = queue.claim().unwrap().unwrap();
        assert_eq!(task.state, State::Running);
        let lock = queue_lock(dir.path());
        let aside = lock.with_extension("aside");
        fs::rename(&lock, &aside).unwrap();
        fs::create_dir(&lock).unwrap();
        let restore = {
            let (lock, aside) = (lock.clone(), aside.clone());
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(60));
                fs::remove_dir(&lock).unwrap();
                fs::rename(&aside, &lock).unwrap();
            })
        };
        assert!(record(&queue, task.id, &Ok(()), 200, Duration::from_millis(5)).is_ok());
        restore.join().unwrap();
        let tasks = queue.tasks().unwrap();
        assert_eq!(tasks[0].state, State::Completed);
        // Given up after the tries: the error is returned (and the task stays as it was).
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-05"),
                day("2024-01-05"),
                Origin::Daily,
            )
            .unwrap();
        let task = queue.claim().unwrap().unwrap();
        fs::rename(&lock, &aside).unwrap();
        fs::create_dir(&lock).unwrap();
        assert!(record(&queue, task.id, &Ok(()), 3, Duration::from_millis(1)).is_err());
        fs::remove_dir(&lock).unwrap();
        fs::rename(&aside, &lock).unwrap();
        assert_eq!(queue.tasks().unwrap()[1].state, State::Running);
    }

    fn queue_lock(root: &Path) -> PathBuf {
        Queue::new(root).lock_path()
    }
    use std::collections::HashMap;
    use std::fs;

    use qrp_data::{BarColumns, Chunk, DataPlane, Date};
    use serde_json::{Value, json};

    use super::*;
    use crate::features::Previews;
    use crate::mock::Mock;
    use crate::notify::Notifier;
    use crate::queue::{INTERRUPTED, Origin, Progress, Refusal, Source, State, Task};

    fn day(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    fn bar(date: &str, code: &str, close: f64) -> Value {
        json!({"Date": date, "Code": code, "O": close, "H": close, "L": close, "C": close,
               "Vo": 1000.0, "AdjFactor": 1.0})
    }

    fn master(date: &str, code: &str) -> Value {
        json!({"Date": date, "Code": code, "CoName": "トヨタ自動車", "S33": "3700",
               "S33Nm": "輸送用機器", "Mkt": "0111", "ProdCat": "011"})
    }

    /// The answers for `entries`, plus for each calendar a 403 for TOPIX of the same period (a
    /// Free plan) and for each master the valuation of the same day.
    fn routes(entries: &[(&str, Value)]) -> HashMap<String, Vec<(u16, String)>> {
        let mut routes: HashMap<String, Vec<(u16, String)>> = entries
            .iter()
            .map(|(key, body)| ((*key).to_owned(), vec![(200, body.to_string())]))
            .collect();
        for (key, _) in entries {
            if let Some(period) = key.strip_prefix("markets/calendar?") {
                routes.insert(
                    format!("indices/bars/daily/topix?{period}"),
                    vec![(403, "not in your plan".to_owned())],
                );
            }
            if let Some(date) = key.strip_prefix("equities/master?date=") {
                let body =
                    json!({"data": [{"Date": date, "Code": "72030", "MktCap": 45_000_000.0}]});
                routes.insert(
                    format!("equities/valuation?date={date}"),
                    vec![(200, body.to_string())],
                );
            }
        }
        routes
    }

    fn write_credential(data_root: &Path, name: &str, mode: u32) {
        let dir = data_root.join("credentials");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        fs::write(&path, "secret-key\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        }
        // The DACL a file made in a temporary folder inherits allows more than its owner, so a key
        // meant to be private is written as the product writes it (the 0o644 one stays as it is).
        #[cfg(windows)]
        if mode & 0o077 == 0 {
            crate::home::replace_file(&path, b"secret-key\n", mode).unwrap();
        }
        // 60000 requests per minute: 1ms apart, so the tests do not wait.
        fs::write(dir.join("jquants-rate-limit"), "60000\n").unwrap();
    }

    fn providers(jquants: &Mock, boj: &Mock) -> Providers {
        use crate::fetch::Provider;
        Providers {
            jquants: Provider::at(Source::Jquants, &jquants.base),
            boj: Provider::at(Source::Boj, &boj.base),
            jpx: Provider::jpx_at(crate::fetch::DEAD),
        }
    }

    fn run_one(queue: &Queue, data_root: &Path, providers: &Providers) -> Task {
        assert!(run_next(queue, data_root, providers).unwrap());
        queue.tasks().unwrap().pop().unwrap()
    }

    /// The answers of a one-session period of 2024-01-`dd`.
    fn one_day(dd: u32) -> Vec<(String, Value)> {
        let date = format!("2024-01-{dd:02}");
        vec![
            (
                format!("markets/calendar?from={date}&to={date}"),
                json!({"data": [{"Date": date, "HolDiv": "1"}]}),
            ),
            (
                format!("equities/bars/daily?date={date}"),
                json!({"data": [bar(&date, "72030", 100.0)]}),
            ),
            (
                format!("equities/master?date={date}"),
                json!({"data": [master(&date, "72030")]}),
            ),
        ]
    }

    fn mock_routes(days: &[u32]) -> HashMap<String, Vec<(u16, String)>> {
        let entries: Vec<(String, Value)> = days.iter().flat_map(|d| one_day(*d)).collect();
        let entries: Vec<(&str, Value)> = entries
            .iter()
            .map(|(key, body)| (key.as_str(), body.clone()))
            .collect();
        routes(&entries)
    }

    fn mock_of(days: &[u32]) -> Mock {
        Mock::start(mock_routes(days))
    }

    /// A data root with the demo placed, as an install leaves it.
    fn with_demo(root: &Path) {
        let dist = root.join("dist");
        fs::create_dir_all(dist.join("demo")).unwrap();
        qrp_data::synthetic::write(&dist.join("demo")).unwrap();
        assert!(crate::demo::install(&dist, root).unwrap());
    }

    /// The weekly trading by type of investor (data.md §4.26): the first fetch asks every
    /// week the plan serves, a later one the weeks published in its period. A week
    /// published again is another row under its own day, and a row is readable from the
    /// day it was published. While sealing is off nothing is asked.
    #[test]
    fn the_weekly_trading_by_type_of_investor_is_fetched_whole_once_then_by_period() {
        use qrp_data::sealed::{FileKeys, install};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let week = |published: &str, start: &str, end: &str, foreign_balance: f64| {
            json!({"PubDate": published, "StDate": start, "EnDate": end, "Section": "TSEPrime",
                   "FrgnSell": 1000.0, "FrgnBuy": 1000.0 + foreign_balance,
                   "FrgnTot": 2000.0 + foreign_balance, "FrgnBal": foreign_balance,
                   "IndBal": "-50"})
        };
        let mut jquants_routes = mock_routes(&[4, 5, 11]);
        jquants_routes.insert(
            "equities/investor-types?to=2024-01-05".to_owned(),
            vec![(
                200,
                json!({"data": [
                    // Told twice: as first published, and as corrected a week later.
                    week("2023-12-28", "2023-12-18", "2023-12-22", 300.0),
                    week("2024-01-04", "2023-12-18", "2023-12-22", 320.0),
                    week("2024-01-04", "2023-12-25", "2023-12-29", -100.0),
                ]})
                .to_string(),
            )],
        );
        jquants_routes.insert(
            "equities/investor-types?from=2024-01-11&to=2024-01-11".to_owned(),
            vec![(
                200,
                json!({"data": [week("2024-01-11", "2024-01-04", "2024-01-05", 40.0)]}).to_string(),
            )],
        );
        let jquants = Mock::start(jquants_routes);
        let boj = Mock::start(HashMap::new());
        let queue = Queue::new(root);
        let providers = providers(&jquants, &boj);
        let fetch = |dd: u32| {
            let date = day(&format!("2024-01-{dd:02}"));
            queue
                .enqueue(Source::Jquants, date, date, Origin::Confirm)
                .unwrap();
            let task = run_one(&queue, root, &providers);
            assert_eq!((task.state, task.reason), (State::Completed, None), "{dd}");
        };
        let asked = |jquants: &Mock| {
            jquants
                .requests()
                .iter()
                .filter(|head| head.contains("equities/investor-types"))
                .count()
        };
        // Sealing off: the relation would hold paid data in the clear, so nothing is asked.
        fetch(4);
        assert_eq!(asked(&jquants), 0);

        install(Arc::new(FileKeys::new(&dir.path().join("keys"))));
        DataPlane::new(root).seal(true).unwrap();
        fetch(5);
        fetch(11);
        assert_eq!(asked(&jquants), 2);
        let view = DataPlane::new(root).open_view().unwrap();
        let declared = view.declared(qrp_data::INVESTOR_TYPES_RELATION).unwrap();
        let balance = qrp_data::INVESTOR_TYPES_FIELDS
            .iter()
            .position(|name| *name == "foreigners_balance")
            .unwrap();
        let individuals = qrp_data::INVESTOR_TYPES_FIELDS
            .iter()
            .position(|name| *name == "individuals_balance")
            .unwrap();
        let mut rows: Vec<(String, String, String, f64, f64)> = declared
            .entity("TSEPrime")
            .iter()
            .flat_map(|chunk| {
                (0..chunk.len()).map(move |i| {
                    let decimal = |field| match chunk.value(field, i) {
                        Some(qrp_data::FieldValue::Decimal(x)) => x,
                        other => panic!("{other:?}"),
                    };
                    let published = chunk.published_at(i).unwrap();
                    // Published before the day of the fetch: readable from then.
                    assert_eq!(chunk.usable_from(i), Some(published));
                    (
                        Date((published / 86_400_000_000) as i32).to_string(),
                        Date(chunk.period(i) as i32).to_string(),
                        Date(chunk.period_end(i).unwrap() as i32).to_string(),
                        decimal(balance),
                        decimal(individuals),
                    )
                })
            })
            .collect();
        rows.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let row = |published: &str, start: &str, end: &str, balance: f64| {
            (
                published.to_owned(),
                start.to_owned(),
                end.to_owned(),
                balance,
                -50.0,
            )
        };
        assert_eq!(
            rows,
            [
                row("2023-12-28", "2023-12-18", "2023-12-22", 300.0),
                row("2024-01-04", "2023-12-18", "2023-12-22", 320.0),
                row("2024-01-04", "2023-12-25", "2023-12-29", -100.0),
                row("2024-01-11", "2024-01-04", "2024-01-05", 40.0),
            ]
        );
    }

    /// The days of a later fetch may be earlier than the stored ones (data.md §4.3).
    #[test]
    fn a_later_task_extends_the_data_plane_backward() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let jquants = mock_of(&[5, 4]);
        let boj = Mock::start(HashMap::new());
        let providers = providers(&jquants, &boj);
        let queue = Queue::new(root);
        for period in ["2024-01-05", "2024-01-04"] {
            queue
                .enqueue(Source::Jquants, day(period), day(period), Origin::Confirm)
                .unwrap();
            let task = run_one(&queue, root, &providers);
            assert_eq!((task.state, task.reason), (State::Completed, None));
        }
        let view = DataPlane::new(root).open_view().unwrap();
        let coverage = view.daily_market_coverage().unwrap();
        assert_eq!(
            (coverage.first, coverage.last),
            (day("2024-01-04"), day("2024-01-05"))
        );
    }

    /// A period that ends before the held days leaves no day out of the calendar: the days
    /// between (here a weekend and a holiday) are asked for and kept (data.md §4.4).
    #[test]
    fn a_task_of_an_earlier_period_keeps_the_calendar_whole() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let mut routes = mock_routes(&[9, 5]);
        let closed = |day: &str| json!({"Date": day, "HolDiv": "0"});
        routes.insert(
            "markets/calendar?from=2024-01-06&to=2024-01-08".to_owned(),
            vec![(
                200,
                json!({"data": [closed("2024-01-06"), closed("2024-01-07"), closed("2024-01-08")]})
                    .to_string(),
            )],
        );
        let jquants = Mock::start(routes);
        let boj = Mock::start(HashMap::new());
        let providers = providers(&jquants, &boj);
        let queue = Queue::new(root);
        for period in ["2024-01-09", "2024-01-05"] {
            queue
                .enqueue(Source::Jquants, day(period), day(period), Origin::Confirm)
                .unwrap();
            let task = run_one(&queue, root, &providers);
            assert_eq!((task.state, task.reason), (State::Completed, None));
        }
        let view = DataPlane::new(root).open_view().unwrap();
        let days: Vec<i32> = view
            .calendar(day("2024-01-01"), day("2024-01-31"))
            .iter()
            .flat_map(|chunk| qrp_data::CalendarColumns::new(chunk).session_dates.to_vec())
            .collect();
        let first = day("2024-01-05").0;
        assert_eq!(days, (first..=first + 4).collect::<Vec<i32>>());
    }

    #[test]
    fn a_completed_jquants_task_ends_the_demo_and_the_screens_read_its_days() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        with_demo(root);
        write_credential(root, "jquants", 0o600);
        let jquants = mock_of(&[4]);
        let boj = Mock::start(HashMap::new());
        let providers = providers(&jquants, &boj);
        let queue = Queue::new(root);
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-04"),
                day("2024-01-04"),
                Origin::Confirm,
            )
            .unwrap();
        let task = run_one(&queue, root, &providers);
        assert_eq!((task.state, task.reason), (State::Completed, None));
        assert!(!crate::demo::active(root));
        let view = crate::features::open_view(root).ok().unwrap();
        assert_eq!(
            view.daily_market_coverage().unwrap().last,
            day("2024-01-04")
        );
    }

    #[test]
    fn a_failed_task_keeps_the_demo_and_its_days_stay_apart() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        with_demo(root);
        write_credential(root, "jquants", 0o600);
        // The first day publishes; the second has no route, so its fetch fails.
        let mut entries = one_day(4);
        entries[0] = (
            "markets/calendar?from=2024-01-04&to=2024-01-05".to_owned(),
            json!({"data": [{"Date": "2024-01-04", "HolDiv": "1"},
                            {"Date": "2024-01-05", "HolDiv": "1"}]}),
        );
        let entries: Vec<(&str, Value)> = entries
            .iter()
            .map(|(key, body)| (key.as_str(), body.clone()))
            .collect();
        let mut answers = routes(&entries);
        answers.insert(
            "equities/bars/daily?date=2024-01-05".to_owned(),
            vec![(500, "down".to_owned())],
        );
        let jquants = Mock::start(answers);
        let boj = Mock::start(HashMap::new());
        let providers = providers(&jquants, &boj);
        let queue = Queue::new(root);
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-04"),
                day("2024-01-05"),
                Origin::Confirm,
            )
            .unwrap();
        let task = run_one(&queue, root, &providers);
        assert_eq!(task.state, State::Failed);
        assert!(crate::demo::active(root));
        let real = DataPlane::new(root).open_view().unwrap();
        assert_eq!(
            real.daily_market_coverage().unwrap().last,
            day("2024-01-04")
        );
        let shown = crate::features::open_view(root).ok().unwrap();
        assert_eq!(
            shown.daily_market_coverage().unwrap().first,
            day("2024-12-02")
        );
        assert_eq!(
            shown.derived_root(),
            Some(root.join("demo").join(qrp_data::DERIVED_DIR).as_path())
        );
    }

    #[test]
    fn fetches_jquants_and_boj_into_the_data_plane() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let mut jquants_routes = routes(&[
            (
                "markets/calendar?from=2024-01-04&to=2024-01-06",
                json!({"data": [
                    {"Date": "2024-01-04", "HolDiv": "1"},
                    {"Date": "2024-01-05", "HolDiv": "1"},
                    {"Date": "2024-01-06", "HolDiv": "0"},
                ]}),
            ),
            // The second page of 2024-01-04 comes by `pagination_key`.
            (
                "equities/bars/daily?date=2024-01-04",
                json!({"data": [bar("2024-01-04", "72030", 100.0)], "pagination_key": "p2"}),
            ),
            (
                "equities/bars/daily?date=2024-01-04&pagination_key=p2",
                json!({"data": [bar("2024-01-04", "67580", 200.0)]}),
            ),
            (
                "equities/bars/daily?date=2024-01-05",
                json!({"data": [bar("2024-01-05", "72030", 101.0)]}),
            ),
            (
                "equities/master?date=2024-01-04",
                json!({"data": [master("2024-01-04", "72030")]}),
            ),
            (
                "equities/master?date=2024-01-05",
                json!({"data": [master("2024-01-05", "72030")]}),
            ),
        ]);
        jquants_routes
            .get_mut("equities/bars/daily?date=2024-01-05")
            .unwrap()
            .insert(0, (429, "slow down".to_owned()));
        // A disclosure at 14:30 is in effect from that day; 2024-01-05 has none (the mock's
        // empty answer).
        jquants_routes.insert(
            "fins/summary?date=2024-01-04".to_owned(),
            vec![(
                200,
                json!({"data": [{"Code": "72030", "DiscDate": "2024-01-04", "DiscTime": "14:30",
                       "DiscNo": "20240104500000", "DocType": "EarnForecastRevision",
                       "CurFYEn": "2024-03-31", "FOP": "4500000000000"}]})
                .to_string(),
            )],
        );
        jquants_routes.insert(
            "indices/bars/daily/topix?from=2024-01-04&to=2024-01-06".to_owned(),
            vec![(
                200,
                json!({"data": [
                    {"Date": "2024-01-04", "O": 2370.0, "H": 2380.0, "L": 2360.0, "C": 2375.0},
                    {"Date": "2024-01-05", "O": 2375.0, "H": 2390.0, "L": 2370.0, "C": 2385.0},
                ]})
                .to_string(),
            )],
        );
        let jquants = Mock::start(jquants_routes);
        // One request per calendar year, from 40 days before; the days outside the task's
        // period and the null after the last value are not stored.
        let boj = Mock::start(routes(&[
            (
                "getDataCode?format=json&lang=jp&db=FM08&startDate=202311&endDate=202312&code=FXERD04",
                json!({"STATUS": 200, "NEXTPOSITION": null, "RESULTSET": [{"SERIES_CODE": "FXERD04",
                       "VALUES": {"SURVEY_DATES": [20231228, 20231229], "VALUES": [141.0, null]}}]}),
            ),
            (
                "getDataCode?format=json&lang=jp&db=FM08&startDate=202311&endDate=202401&code=FXERD04",
                json!({"STATUS": 200, "NEXTPOSITION": null, "RESULTSET": [{"SERIES_CODE": "FXERD04",
                       "VALUES": {"SURVEY_DATES": [20231228, 20240104, 20240105, 20240108],
                                  "VALUES": [141.0, 143.5, 144.0, null]}}]}),
            ),
        ]));
        let queue = Queue::new(root);
        let providers = providers(&jquants, &boj);
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-04"),
                day("2024-01-06"),
                Origin::Confirm,
            )
            .unwrap();
        let task = run_one(&queue, root, &providers);
        assert_eq!((task.state, task.reason), (State::Completed, None));
        queue
            .enqueue(
                Source::Boj,
                day("2023-12-29"),
                day("2024-01-08"),
                Origin::Confirm,
            )
            .unwrap();
        let task = run_one(&queue, root, &providers);
        assert_eq!((task.state, task.reason), (State::Completed, None));
        assert!(!run_next(&queue, root, &providers).unwrap());

        let view = DataPlane::new(root).open_view().unwrap();
        let mut ids: Vec<&str> = view.instrument_ids().collect();
        ids.sort();
        assert_eq!(ids, ["JP_6758", "JP_7203"]);
        let closes: Vec<f64> = view
            .daily_market(&["JP_7203"], day("2024-01-04"), day("2024-01-05"))
            .to_vecs()
            .iter()
            .flatten()
            .flat_map(|chunk| BarColumns::new(chunk).close.to_vec())
            .collect();
        assert_eq!(closes, [100.0, 101.0]);
        let fx = view.fx_usdjpy(day("2024-01-01"), day("2024-01-31"));
        assert_eq!(fx.iter().map(Chunk::len).sum::<usize>(), 2);
        let topix = view.index_topix(day("2024-01-01"), day("2024-01-31"));
        assert_eq!(topix.iter().map(Chunk::len).sum::<usize>(), 2);
        let valuation = view.daily_valuation(&["JP_7203"], day("2024-01-04"), day("2024-01-05"));
        assert_eq!(valuation.chunks(0).map(|c| c.len()).sum::<usize>(), 2);
        let fins = view.fins(&["JP_7203"], day("2024-01-01"), day("2024-01-31"));
        let fins: Vec<i32> = fins
            .chunks(0)
            .flat_map(|c| qrp_data::FinsColumns::new(&c).session_dates.to_vec())
            .collect();
        assert_eq!(fins, [day("2024-01-04").0]);

        // The J-Quants key goes in the `x-api-key` header; the 日本銀行 API takes none.
        // 2024-01-05's bars were answered 429 once and sent again. Per task the calendar and
        // TOPIX, per day the bars (01-04 in 2 pages), the master, the valuation and
        // `fins/summary` and `fins/earnings-date` of the days not yet asked (01-04, then 01-05).
        // The six requests of the Standard plan are refused on 01-04 and not asked again.
        let requests = jquants.requests();
        assert_eq!(requests.len(), 20);
        assert!(requests.iter().all(|r| r.contains("x-api-key: secret-key")));
        assert_eq!(boj.requests().len(), 2);
        assert!(boj.requests().iter().all(|r| !r.contains("secret-key")));
    }

    /// With a plan that serves them (Standard), each session asks the 信用取引残高 applied
    /// for on the day and published on it, the day's 業種別空売り比率, the 空売り残高報告 and
    /// the 日々公表信用取引残高 published on the day and the day's bars of the indices. A day
    /// refused after an answered one is left out, and so is a day whose answer the Data Plane
    /// rejects; neither fails the fetch or holds back the day's bars or the other requests.
    /// TOPIX is asked once per fetch, for the fetch's period. A session whose TOPIX the
    /// source had not told yet when its day was fetched is asked for again by the next
    /// fetch, from that session on.
    #[test]
    fn a_session_whose_topix_was_not_told_yet_is_asked_for_again_by_the_next_fetch() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let topix =
            |date: &str| json!({"Date": date, "O": 2370.0, "H": 2380.0, "L": 2360.0, "C": 2375.0});
        let mut jquants_routes = mock_routes(&[4, 5, 9]);
        // The first fetch (01-04) is told its day; the second (01-05) is told nothing yet.
        jquants_routes.insert(
            "indices/bars/daily/topix?from=2024-01-04&to=2024-01-04".to_owned(),
            vec![(200, json!({"data": [topix("2024-01-04")]}).to_string())],
        );
        jquants_routes.insert(
            "indices/bars/daily/topix?from=2024-01-05&to=2024-01-05".to_owned(),
            vec![(200, json!({"data": []}).to_string())],
        );
        // The third (01-09) asks from 01-05 on, and is told both days.
        jquants_routes.insert(
            "indices/bars/daily/topix?from=2024-01-05&to=2024-01-09".to_owned(),
            vec![(
                200,
                json!({"data": [topix("2024-01-05"), topix("2024-01-09")]}).to_string(),
            )],
        );
        let jquants = Mock::start(jquants_routes);
        let boj = Mock::start(HashMap::new());
        let queue = Queue::new(root);
        let providers = providers(&jquants, &boj);
        let held = || {
            let view = DataPlane::new(root).open_view().unwrap();
            view.index_topix(day("2024-01-01"), day("2024-01-31"))
                .iter()
                .flat_map(|chunk| qrp_data::TopixColumns::new(chunk).session_dates.to_vec())
                .map(|date| Date(date).to_string())
                .collect::<Vec<_>>()
        };
        for (dd, expected) in [
            (4, vec!["2024-01-04"]),
            (5, vec!["2024-01-04"]),
            (9, vec!["2024-01-04", "2024-01-05", "2024-01-09"]),
        ] {
            let date = day(&format!("2024-01-{dd:02}"));
            queue
                .enqueue(Source::Jquants, date, date, Origin::Confirm)
                .unwrap();
            let task = run_one(&queue, root, &providers);
            assert_eq!((task.state, task.reason), (State::Completed, None), "{dd}");
            assert_eq!(held(), expected, "{dd}");
        }
    }

    #[test]
    fn a_plan_that_serves_them_fetches_what_the_standard_plan_adds() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let mut entries: Vec<(String, Value)> =
            [4, 5, 9].iter().flat_map(|d| one_day(*d)).collect();
        entries.push((
            "markets/calendar?from=2024-01-04&to=2024-01-09".to_owned(),
            json!({"data": [
                {"Date": "2024-01-04", "HolDiv": "1"}, {"Date": "2024-01-05", "HolDiv": "1"},
                {"Date": "2024-01-06", "HolDiv": "0"}, {"Date": "2024-01-07", "HolDiv": "0"},
                {"Date": "2024-01-08", "HolDiv": "3"}, {"Date": "2024-01-09", "HolDiv": "1"},
            ]}),
        ));
        let entries: Vec<(&str, Value)> = entries
            .iter()
            .map(|(key, body)| (key.as_str(), body.clone()))
            .collect();
        let mut jquants_routes = routes(&entries);
        let margin = |date: &str, published: Option<&str>, long: f64| {
            let mut row = json!({"Date": date, "Code": "72030", "IssType": "2",
                "ShrtVol": 1000.0, "LongVol": long});
            if let Some(published) = published {
                row["PubDate"] = json!(published);
            }
            json!({"data": [row]})
        };
        let ratio = |date: &str| {
            json!({"data": [{"Date": date, "S33": "3700", "SellExShortVa": 5.0e9,
                "ShrtWithResVa": 2.0e9, "ShrtNoResVa": 1.0e9}]})
        };
        let refused = json!({"message": "refused"});
        let empty = json!({"data": []});
        let report = |published: &str| {
            json!({"data": [{"DiscDate": published, "CalcDate": "2024-01-03", "Code": "72030",
                "SSName": "Example Capital", "ShrtPosToSO": 0.0053}]})
        };
        let alert = |published: &str| {
            json!({"data": [{"PubDate": published, "AppDate": "2024-01-03", "Code": "72030",
                "ShrtOut": 11.0, "TSEMrgnRegCls": "001"}]})
        };
        let index =
            |date: &str, code: &str| json!({"data": [{"Date": date, "Code": code, "C": 1200.5}]});
        for (key, status, body) in [
            // The 空売り残高報告 and the 日々公表信用取引残高 published on each day, and the
            // indices' bars. 01-05's bars carry a code that is not four of 0-9 and A-F: the
            // answer is rejected and that day of that request is left out.
            (
                "markets/short-sale-report?disc_date=2024-01-04",
                200,
                report("2024-01-04"),
            ),
            (
                "markets/short-sale-report?disc_date=2024-01-05",
                200,
                empty.clone(),
            ),
            (
                "markets/short-sale-report?disc_date=2024-01-09",
                200,
                report("2024-01-09"),
            ),
            (
                "markets/margin-alert?date=2024-01-04",
                200,
                alert("2024-01-04"),
            ),
            (
                "markets/margin-alert?date=2024-01-05",
                200,
                alert("2024-01-05"),
            ),
            ("markets/margin-alert?date=2024-01-09", 200, empty.clone()),
            (
                "indices/bars/daily?date=2024-01-04",
                200,
                index("2024-01-04", "0028"),
            ),
            (
                "indices/bars/daily?date=2024-01-05",
                200,
                index("2024-01-05", "TOPX"),
            ),
            (
                "indices/bars/daily?date=2024-01-09",
                200,
                index("2024-01-09", "0028"),
            ),
            // 01-04: the residue applied for that day (published the next session) and none
            // published on it.
            (
                "markets/margin-interest?date=2024-01-04",
                200,
                margin("2024-01-04", Some("2024-01-05"), 5000.0),
            ),
            (
                "markets/margin-interest?published_date=2024-01-04",
                200,
                empty.clone(),
            ),
            (
                "markets/short-ratio?date=2024-01-04",
                200,
                ratio("2024-01-04"),
            ),
            // 01-05: the same row again by its published day (nothing new), a refused day of
            // the ratio.
            (
                "markets/margin-interest?date=2024-01-05",
                200,
                empty.clone(),
            ),
            (
                "markets/margin-interest?published_date=2024-01-05",
                200,
                margin("2024-01-04", Some("2024-01-05"), 5000.0),
            ),
            ("markets/short-ratio?date=2024-01-05", 400, refused),
            // 01-09: an answer that is not the endpoint's (a negative residue) leaves that
            // day of the request by the applied day out; the ratio is asked again after its
            // refused day.
            (
                "markets/margin-interest?date=2024-01-09",
                200,
                margin("2024-01-09", Some("2024-01-10"), -1.0),
            ),
            (
                "markets/margin-interest?published_date=2024-01-09",
                200,
                empty,
            ),
            (
                "markets/short-ratio?date=2024-01-09",
                200,
                ratio("2024-01-09"),
            ),
        ] {
            jquants_routes.insert(key.to_owned(), vec![(status, body.to_string())]);
        }
        let jquants = Mock::start(jquants_routes);
        let boj = Mock::start(HashMap::new());
        let queue = Queue::new(root);
        let providers = providers(&jquants, &boj);
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-04"),
                day("2024-01-09"),
                Origin::Confirm,
            )
            .unwrap();
        let task = run_one(&queue, root, &providers);
        assert_eq!((task.state, task.reason), (State::Completed, None));

        let view = DataPlane::new(root).open_view().unwrap();
        let margin = view.margin_interest(&["JP_7203"], day("2024-01-01"), day("2024-01-31"));
        assert_eq!(margin.chunks(0).map(|c| c.len()).sum::<usize>(), 1);
        let ratio = view.short_ratio(day("2024-01-01"), day("2024-01-31"));
        assert_eq!(ratio.iter().map(Chunk::len).sum::<usize>(), 2);
        let bars = view.daily_market(&["JP_7203"], day("2024-01-04"), day("2024-01-09"));
        assert_eq!(bars.chunks(0).map(|c| c.len()).sum::<usize>(), 3);
        let shorts = view.short_positions(&["JP_7203"], day("2024-01-01"), day("2024-01-31"));
        assert_eq!(shorts.chunks(0).map(|c| c.len()).sum::<usize>(), 2);
        let alerts = view.margin_alert(&["JP_7203"], day("2024-01-01"), day("2024-01-31"));
        assert_eq!(alerts.chunks(0).map(|c| c.len()).sum::<usize>(), 2);
        // The indices' bars of 01-04 and 01-09: 01-05's answer was rejected and left out.
        let indices = view.index_bars(day("2024-01-01"), day("2024-01-31"));
        assert_eq!(indices.iter().map(Chunk::len).sum::<usize>(), 2);
        // Every request was asked on each of the three sessions: a rejected or refused day
        // does not end a request.
        let asked = |prefix: &str| {
            let requests = jquants.requests();
            requests.iter().filter(|r| r.contains(prefix)).count()
        };
        assert_eq!(asked("markets/margin-interest?date="), 3);
        assert_eq!(asked("markets/margin-interest?published_date="), 3);
        assert_eq!(asked("markets/short-ratio?date="), 3);
        assert_eq!(asked("markets/short-sale-report?disc_date="), 3);
        assert_eq!(asked("markets/margin-alert?date="), 3);
        assert_eq!(asked("indices/bars/daily?date="), 3);
    }

    /// `refetch-fins` asks `fins/summary` and `fins/earnings-date` of every day from the
    /// subscription's first day through the last session and publishes the `fins` rows that
    /// differ; the other relations are neither asked nor written. The same answers again
    /// publish nothing.
    #[test]
    fn fins_is_fetched_again_and_only_the_rows_that_differ_are_published() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let entries: Vec<(String, Value)> = [4, 5].iter().flat_map(|d| one_day(*d)).collect();
        let entries: Vec<(&str, Value)> = entries
            .iter()
            .map(|(key, body)| (key.as_str(), body.clone()))
            .collect();
        let mut jquants_routes = routes(&entries);
        let revision = |forecast: &str| {
            json!({"data": [{"Code": "72030", "DiscDate": "2024-01-05", "DiscTime": "14:30",
                "DiscNo": "20240105500000", "DocType": "EarnForecastRevision",
                "CurFYEn": "2024-03-31", "FOP": forecast}]})
            .to_string()
        };
        // The daily fetch receives one forecast; the answer is another afterwards.
        jquants_routes.insert(
            "fins/summary?date=2024-01-05".to_owned(),
            vec![(200, revision("4500")), (200, revision("4700"))],
        );
        jquants_routes.insert(
            "equities/bars/daily?code=72030&from=1900-01-01&to=1900-01-01".to_owned(),
            vec![(
                400,
                json!({"message":
                    "Your subscription covers the following dates: 2024-01-04 ~ 2024-03-29. "})
                .to_string(),
            )],
        );
        let jquants = Mock::start(jquants_routes);
        let boj = Mock::start(HashMap::new());
        let queue = Queue::new(root);
        let providers = providers(&jquants, &boj);
        for dd in ["04", "05"] {
            let date = day(&format!("2024-01-{dd}"));
            queue
                .enqueue(Source::Jquants, date, date, Origin::Confirm)
                .unwrap();
            let task = run_one(&queue, root, &providers);
            assert_eq!((task.state, task.reason), (State::Completed, None));
        }
        let forecast = || -> Vec<Option<f64>> {
            let view = DataPlane::new(root).open_view().unwrap();
            let fins = view.fins(&["JP_7203"], day("2024-01-01"), day("2024-01-31"));
            fins.chunks(0)
                .flat_map(|c| {
                    let columns = qrp_data::FinsColumns::new(&c);
                    (0..c.len())
                        .map(|k| columns.row(k).numbers[10])
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        assert_eq!(forecast(), [Some(4500.0)]);
        let view_before = DataPlane::new(root).open_view().unwrap().number();
        let asked_before = jquants.requests().len();

        let mut told = 0;
        let done =
            crate::fetch::refetch_fins(root, &providers.jquants, &mut |days| told = days).unwrap();
        assert_eq!((done.days, done.unanswered, told), (2, 0, 2));
        assert_eq!((done.rebuilt.sessions, done.rebuilt.sessions_left), (1, 1));
        assert_eq!(done.view, Some(view_before + 1));
        assert_eq!(forecast(), [Some(4700.0)]);
        // The coverage check, then the two requests of each of the two days.
        let requests = jquants.requests();
        let asked = &requests[asked_before..];
        assert_eq!(asked.len(), 5);
        assert!(asked[1..].iter().all(|r| r.contains("/fins/")));

        let again = crate::fetch::refetch_fins(root, &providers.jquants, &mut |_| ()).unwrap();
        assert_eq!(again.view, None);
    }

    /// `fetch-standard` asks the six requests of the Standard plan for the sessions already
    /// fetched (from the day given), publishes their rows by month and writes no other
    /// relation; the same answers again publish nothing, and a plan that serves none of the
    /// requests is asked once each.
    #[test]
    fn the_standard_relations_are_fetched_for_the_sessions_already_there() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let coverage = (
            "equities/bars/daily?code=72030&from=1900-01-01&to=1900-01-01".to_owned(),
            vec![(
                400,
                json!({"message":
                    "Your subscription covers the following dates: 2024-01-04 ~ 2024-03-29. "})
                .to_string(),
            )],
        );
        // The plan of the daily fetch serves none of the six.
        let boj = Mock::start(HashMap::new());
        let queue = Queue::new(root);
        let light = {
            let mut light = mock_routes(&[4, 5]);
            light.insert(coverage.0.clone(), coverage.1.clone());
            Mock::start(light)
        };
        let light_providers = providers(&light, &boj);
        for dd in ["04", "05"] {
            let date = day(&format!("2024-01-{dd}"));
            queue
                .enqueue(Source::Jquants, date, date, Origin::Confirm)
                .unwrap();
            let task = run_one(&queue, root, &light_providers);
            assert_eq!((task.state, task.reason), (State::Completed, None));
        }
        let asked_before = light.requests().len();
        let none = crate::fetch::fetch_standard(
            root,
            &light_providers.jquants,
            None,
            None,
            &mut |_, _| (),
        )
        .unwrap();
        assert_eq!((none.sessions, none.views), (2, 0));
        assert!(none.requests.iter().all(|r| r.stopped && !r.answered));
        // The coverage check and each of the six once.
        assert_eq!(light.requests().len() - asked_before, 7);

        let margin = |date: &str, published: &str| {
            json!({"data": [{"Date": date, "PubDate": published, "Code": "72030",
                "IssType": "2", "ShrtVol": 1000.0, "LongVol": 5000.0}]})
        };
        let ratio = |date: &str| {
            json!({"data": [{"Date": date, "S33": "3700", "SellExShortVa": 5.0e9,
                "ShrtWithResVa": 2.0e9, "ShrtNoResVa": 1.0e9}]})
        };
        let empty = json!({"data": []});
        let mut standard = HashMap::new();
        standard.insert(coverage.0, coverage.1);
        for (key, body) in [
            (
                "markets/margin-interest?date=2024-01-04",
                margin("2024-01-04", "2024-01-05"),
            ),
            (
                "markets/margin-interest?published_date=2024-01-04",
                empty.clone(),
            ),
            ("markets/short-ratio?date=2024-01-04", ratio("2024-01-04")),
            ("markets/margin-interest?date=2024-01-05", empty.clone()),
            (
                "markets/margin-interest?published_date=2024-01-05",
                margin("2024-01-04", "2024-01-05"),
            ),
            ("markets/short-ratio?date=2024-01-05", ratio("2024-01-05")),
            (
                "markets/short-sale-report?disc_date=2024-01-04",
                empty.clone(),
            ),
            (
                "markets/short-sale-report?disc_date=2024-01-05",
                json!({"data": [{"DiscDate": "2024-01-05", "CalcDate": "2024-01-04",
                    "Code": "72030", "SSName": "Example Capital", "ShrtPosToSO": 0.0053}]}),
            ),
            (
                "indices/bars/daily?date=2024-01-04",
                json!({"data": [{"Date": "2024-01-04", "Code": "0028", "C": 1200.5}]}),
            ),
            (
                "indices/bars/daily?date=2024-01-05",
                json!({"data": [{"Date": "2024-01-05", "Code": "0028", "C": 1201.5}]}),
            ),
        ] {
            standard.insert(key.to_owned(), vec![(200, body.to_string())]);
        }
        let standard = Mock::start(standard);
        let providers = providers(&standard, &boj);
        let rows = || {
            let view = DataPlane::new(root).open_view().unwrap();
            let margin = view.margin_interest(&["JP_7203"], day("2024-01-01"), day("2024-01-31"));
            let ratio = view.short_ratio(day("2024-01-01"), day("2024-01-31"));
            let bars = view.daily_market(&["JP_7203"], day("2024-01-01"), day("2024-01-31"));
            (
                margin.chunks(0).map(|c| c.len()).sum::<usize>(),
                ratio.iter().map(Chunk::len).sum::<usize>(),
                bars.chunks(0).map(|c| c.len()).sum::<usize>(),
                view.number(),
            )
        };
        let before = rows();
        assert_eq!((before.0, before.1, before.2), (0, 0, 2));

        // From the second session only.
        let from = Some(day("2024-01-05"));
        let mut told = Vec::new();
        let part =
            crate::fetch::fetch_standard(root, &providers.jquants, from, None, &mut |month, n| {
                told.push((month.to_owned(), n))
            })
            .unwrap();
        assert_eq!((part.sessions, part.views), (1, 1));
        assert_eq!(told, [("2024-01".to_owned(), 1)]);
        assert_eq!(rows(), (1, 1, 2, before.3 + 1));

        let all =
            crate::fetch::fetch_standard(root, &providers.jquants, None, None, &mut |_, _| ())
                .unwrap();
        assert_eq!((all.sessions, all.views), (2, 1));
        assert_eq!(
            all.requests.map(|r| (r.answered, r.stopped, r.rows)),
            [
                (true, false, 1),
                (true, false, 1),
                (true, false, 2),
                (true, false, 1),
                // This plan does not serve the 日々公表信用取引残高: asked once.
                (false, true, 0),
                (true, false, 2),
            ]
        );
        let view = DataPlane::new(root).open_view().unwrap();
        let shorts = view.short_positions(&["JP_7203"], day("2024-01-01"), day("2024-01-31"));
        assert_eq!(shorts.chunks(0).map(|c| c.len()).sum::<usize>(), 1);
        let indices = view.index_bars(day("2024-01-01"), day("2024-01-31"));
        assert_eq!(indices.iter().map(Chunk::len).sum::<usize>(), 2);
        assert_eq!(rows(), (1, 2, 2, before.3 + 2));
        // Only the coverage check and the requests of the Standard plan were asked.
        assert!(standard.requests().iter().all(|r| r.contains("markets/")
            || r.contains("indices/bars/daily?date=")
            || r.contains("code=72030")));

        let again =
            crate::fetch::fetch_standard(root, &providers.jquants, None, None, &mut |_, _| ())
                .unwrap();
        assert_eq!((again.sessions, again.views), (2, 0));
        assert_eq!(rows().3, before.3 + 2);
    }

    /// A request whose answers are rejected on five sessions in a row is not asked any more
    /// in the fetch: the answers are not of the shape read. Nothing is published of them,
    /// and the fetch does not fail.
    #[test]
    fn a_request_rejected_five_sessions_in_a_row_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let coverage = (
            "equities/bars/daily?code=72030&from=1900-01-01&to=1900-01-01".to_owned(),
            vec![(
                400,
                json!({"message":
                    "Your subscription covers the following dates: 2024-01-04 ~ 2024-03-29. "})
                .to_string(),
            )],
        );
        let days = [4, 5, 6, 7, 8, 9, 10];
        let boj = Mock::start(HashMap::new());
        let queue = Queue::new(root);
        let light = {
            let mut light = mock_routes(&days);
            light.insert(coverage.0.clone(), coverage.1.clone());
            Mock::start(light)
        };
        let light_providers = providers(&light, &boj);
        for dd in days {
            let date = day(&format!("2024-01-{dd:02}"));
            queue
                .enqueue(Source::Jquants, date, date, Origin::Confirm)
                .unwrap();
            let task = run_one(&queue, root, &light_providers);
            assert_eq!((task.state, task.reason), (State::Completed, None));
        }
        // Only the indices' bars are served, and each day's carry a code that is not read.
        let mut standard = HashMap::new();
        standard.insert(coverage.0, coverage.1);
        for dd in days {
            let date = format!("2024-01-{dd:02}");
            standard.insert(
                format!("indices/bars/daily?date={date}"),
                vec![(
                    200,
                    json!({"data": [{"Date": date, "Code": "TOPX", "C": 1200.5}]}).to_string(),
                )],
            );
        }
        let standard = Mock::start(standard);
        let providers = providers(&standard, &boj);
        let done =
            crate::fetch::fetch_standard(root, &providers.jquants, None, None, &mut |_, _| ())
                .unwrap();
        assert_eq!(done.views, 0);
        let bars = done.requests[5];
        assert_eq!(
            (bars.answered, bars.stopped, bars.rows, bars.days_rejected),
            (true, true, 0, 5)
        );
        let asked = standard
            .requests()
            .iter()
            .filter(|r| r.contains("indices/bars/daily?date="))
            .count();
        assert_eq!(asked, 5);
    }

    /// After a fetch, the rows that hold each read field are recorded by endpoint, and a
    /// read field that none of the rows holds is told (`quantsdig doctor` prints the lines).
    /// A later fetch whose rows hold it clears it; an endpoint that gave no row keeps what
    /// was recorded.
    #[test]
    fn a_read_field_in_none_of_the_rows_received_is_recorded_and_told() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let mut entries = one_day(4);
        entries.extend(one_day(5));
        // 01-05: the bars carry `Va`, and the master every field read of it.
        entries.retain(|(key, _)| !key.ends_with("date=2024-01-05") || key.contains("calendar"));
        let mut with_turnover = bar("2024-01-05", "72030", 101.0);
        with_turnover["Va"] = json!(101_000.0);
        entries.push((
            "equities/bars/daily?date=2024-01-05".to_owned(),
            json!({"data": [with_turnover]}),
        ));
        let mut whole = master("2024-01-05", "72030");
        whole["ScaleCat"] = json!("TOPIX Core30");
        whole["Mrgn"] = json!("2");
        entries.push((
            "equities/master?date=2024-01-05".to_owned(),
            json!({"data": [whole]}),
        ));
        let entries: Vec<(&str, Value)> = entries
            .iter()
            .map(|(key, body)| (key.as_str(), body.clone()))
            .collect();
        let jquants = Mock::start(routes(&entries));
        let boj = Mock::start(HashMap::new());
        let queue = Queue::new(root);
        let providers = providers(&jquants, &boj);
        let fetch_day = |dd: &str| {
            let date = day(&format!("2024-01-{dd}"));
            queue
                .enqueue(Source::Jquants, date, date, Origin::Confirm)
                .unwrap();
            let task = run_one(&queue, root, &providers);
            assert_eq!((task.state, task.reason), (State::Completed, None));
        };

        assert_eq!(crate::fetch::absent_fields(root), [] as [String; 0]);
        // The stand-in's rows of 01-04 have no `Va`, `ScaleCat` or `Mrgn`.
        fetch_day("04");
        let told = crate::fetch::absent_fields(root);
        let told: Vec<&str> = told.iter().map(String::as_str).collect();
        assert_eq!(
            told,
            [
                "J-Quants equities/bars/daily: the field Va that is read was in none of the 1 rows of the fetch through 2024-01-04",
                "J-Quants equities/master: the field ScaleCat that is read was in none of the 1 rows of the fetch through 2024-01-04",
                "J-Quants equities/master: the field Mrgn that is read was in none of the 1 rows of the fetch through 2024-01-04",
            ]
        );
        let recorded: Value =
            serde_json::from_slice(&fs::read(crate::fetch::fields_path(root)).unwrap()).unwrap();
        let bars = &recorded["endpoints"]["equities/bars/daily"];
        assert_eq!(bars["rows"], 1);
        assert_eq!(
            (&bars["present"]["C"], &bars["present"]["Va"]),
            (&json!(1), &json!(0))
        );
        // No disclosure was answered: nothing is known of `fins/summary`.
        assert!(recorded["endpoints"]["fins/summary"].is_null());

        fetch_day("05");
        assert_eq!(crate::fetch::absent_fields(root), [] as [String; 0]);
        let recorded: Value =
            serde_json::from_slice(&fs::read(crate::fetch::fields_path(root)).unwrap()).unwrap();
        assert_eq!(
            recorded["endpoints"]["equities/master"]["fetched_to"],
            "2024-01-05"
        );
    }

    /// A period that begins before the subscription's first day (it moves forward every day,
    /// so a plan confirmed or resumed later can) is narrowed to the subscription's days.
    #[test]
    fn a_period_before_the_subscription_is_narrowed_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let covers = json!({"message":
            "Your subscription covers the following dates: 2024-01-05 ~ 2024-03-29. "});
        let mut jquants_routes = routes(&[
            (
                "markets/calendar?from=2024-01-05&to=2024-01-06",
                json!({"data": [
                    {"Date": "2024-01-05", "HolDiv": "1"},
                    {"Date": "2024-01-06", "HolDiv": "0"},
                ]}),
            ),
            (
                "equities/bars/daily?date=2024-01-05",
                json!({"data": [bar("2024-01-05", "72030", 101.0)]}),
            ),
            (
                "equities/master?date=2024-01-05",
                json!({"data": [master("2024-01-05", "72030")]}),
            ),
        ]);
        for period in [
            "from=2024-01-04&to=2024-01-06",
            "from=2023-12-01&to=2023-12-29",
        ] {
            jquants_routes.insert(
                format!("markets/calendar?{period}"),
                vec![(400, covers.to_string())],
            );
        }
        let jquants = Mock::start(jquants_routes);
        let boj = Mock::start(HashMap::new());
        let providers = providers(&jquants, &boj);
        let queue = Queue::new(root);
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-04"),
                day("2024-01-06"),
                Origin::Resume,
            )
            .unwrap();
        let task = run_one(&queue, root, &providers);
        assert_eq!((task.state, task.reason), (State::Completed, None));
        assert_eq!(task.completed_through, Some(day("2024-01-05")));
        let narrowed = crate::queue::Narrowed {
            from: day("2024-01-05"),
            to: day("2024-01-06"),
            gap: None,
        };
        assert_eq!(task.progress.narrowed, Some(narrowed));
        let view = DataPlane::new(root).open_view().unwrap();
        let bars = view.daily_market(&["JP_7203"], day("2024-01-01"), day("2024-01-31"));
        assert_eq!(bars.chunks(0).map(|c| c.len()).sum::<usize>(), 1);

        // A period wholly before the subscription fails without asking for any day.
        queue
            .enqueue(
                Source::Jquants,
                day("2023-12-01"),
                day("2023-12-29"),
                Origin::Confirm,
            )
            .unwrap();
        let task = run_one(&queue, root, &providers);
        assert_eq!(task.state, State::Failed);
        assert_eq!(
            task.reason.as_deref(),
            Some(crate::fetch::PERIOD_OUTSIDE_SUBSCRIPTION)
        );
        assert!(
            jquants
                .requests()
                .iter()
                .all(|r| !r.contains("date=2023-12") && !r.contains("date=2024-01-04"))
        );
    }

    /// Narrowing that would leave a hole after the fetched days stops before fetching any day
    /// and names the hole's weekdays.
    #[test]
    fn narrowing_that_leaves_a_hole_after_the_fetched_days_fails() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let covers = json!({"message":
            "Your subscription covers the following dates: 2024-01-09 ~ 2024-03-29. "});
        let mut jquants_routes = routes(&[
            (
                "markets/calendar?from=2024-01-04&to=2024-01-04",
                json!({"data": [{"Date": "2024-01-04", "HolDiv": "1"}]}),
            ),
            (
                "equities/bars/daily?date=2024-01-04",
                json!({"data": [bar("2024-01-04", "72030", 100.0)]}),
            ),
            (
                "equities/master?date=2024-01-04",
                json!({"data": [master("2024-01-04", "72030")]}),
            ),
            (
                "markets/calendar?from=2024-01-09&to=2024-01-10",
                json!({"data": [
                    {"Date": "2024-01-09", "HolDiv": "1"},
                    {"Date": "2024-01-10", "HolDiv": "1"},
                ]}),
            ),
        ]);
        jquants_routes.insert(
            "markets/calendar?from=2024-01-05&to=2024-01-10".to_owned(),
            vec![(400, covers.to_string())],
        );
        let jquants = Mock::start(jquants_routes);
        let boj = Mock::start(HashMap::new());
        let providers = providers(&jquants, &boj);
        let queue = Queue::new(root);
        let run = |from: &str, to: &str| {
            queue
                .enqueue(Source::Jquants, day(from), day(to), Origin::Daily)
                .unwrap();
            run_one(&queue, root, &providers)
        };
        let task = run("2024-01-04", "2024-01-04");
        assert_eq!((task.state, task.reason), (State::Completed, None));
        let task = run("2024-01-05", "2024-01-10");
        assert_eq!(task.state, State::Failed);
        assert_eq!(task.reason.as_deref(), Some(crate::fetch::PERIOD_GAP));
        let gap = crate::queue::Gap {
            from: day("2024-01-05"),
            to: day("2024-01-08"),
        };
        assert_eq!(task.progress.narrowed.and_then(|n| n.gap), Some(gap));
        assert_eq!(task.completed_through, None);
        let asked = jquants.requests();
        assert!(asked.iter().all(|r| !r.contains("date=2024-01-09")));
        let view = DataPlane::new(root).open_view().unwrap();
        assert_eq!(
            view.daily_market_coverage().map(|c| c.last),
            Some(day("2024-01-04"))
        );
    }

    /// A 400 without the subscription's days, and a 400 for the narrowed period, fail the task
    /// with the 400.
    #[test]
    fn a_calendar_400_that_cannot_be_narrowed_fails_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let covers = json!({"message":
            "Your subscription covers the following dates: 2024-01-05 ~ 2024-03-29. "});
        let mut jquants_routes = HashMap::new();
        jquants_routes.insert(
            "markets/calendar?from=2024-01-04&to=2024-01-06".to_owned(),
            vec![(400, json!({"message": "Bad request"}).to_string())],
        );
        jquants_routes.insert(
            "markets/calendar?from=2024-02-01&to=2024-02-02".to_owned(),
            vec![(400, covers.to_string())],
        );
        for period in [
            "from=2024-01-04&to=2024-02-02",
            "from=2024-01-05&to=2024-02-02",
        ] {
            jquants_routes.insert(
                format!("markets/calendar?{period}"),
                vec![(400, covers.to_string())],
            );
        }
        let jquants = Mock::start(jquants_routes);
        let boj = Mock::start(HashMap::new());
        let providers = providers(&jquants, &boj);
        let queue = Queue::new(root);
        // The first: a 400 without the subscription's days. The second: the period lies in the
        // days the answer names, so it cannot be narrowed. The third: narrowed to 01-05, and
        // the narrowed period is answered 400 again.
        for (from, to) in [
            ("2024-01-04", "2024-01-06"),
            ("2024-02-01", "2024-02-02"),
            ("2024-01-04", "2024-02-02"),
        ] {
            queue
                .enqueue(Source::Jquants, day(from), day(to), Origin::Confirm)
                .unwrap();
            let task = run_one(&queue, root, &providers);
            assert_eq!(task.state, State::Failed, "{from} ~ {to}");
            assert_eq!(
                task.reason.as_deref(),
                Some("JQUANTS_HTTP_400"),
                "{from} ~ {to}"
            );
        }
        assert_eq!(
            jquants
                .requests()
                .iter()
                .filter(|r| r.contains("markets/calendar"))
                .count(),
            4
        );
        assert!(jquants.requests().iter().all(|r| !r.contains("date=")));
    }

    #[test]
    fn the_compute_after_a_daily_fetch_brings_the_derived_store_up_to_the_fetched_day() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        qrp_strategy::StrategyStore::new(root)
            .save(
                None,
                "前日比",
                &qrp_strategy::script::lift(&qrp_strategy::Definition {
                    chart_reads: Vec::new(),
                    exit_held: None,
                    selection: None,
                    exit_signal: None,
                    exit_threshold: None,
                    declarations: "import primary jquants.equity.daily as s".into(),
                    filter: None,
                    entry: "linear_score(s.close/cumulative_max(s.close,start=\"2024-01-04T00:00:00+00:00\"),0.9,1)".into(),
                    exit: "s.close<0.98*cumulative_max(s.close,start=\"2024-01-04T00:00:00+00:00\")".into(),
                    exit1: None,
                    entry_threshold: qrp_strategy::Threshold::Value(0.4),
                    exit1_ratio: None,
                    exit_more_ratios: Vec::new(),
                }),
                "2026-10-21T00:00:00Z",
            )
            .unwrap();
        let days = |date: &str| {
            routes(&[
                (
                    &format!("markets/calendar?from={date}&to={date}"),
                    json!({"data": [{"Date": date, "HolDiv": "1"}]}),
                ),
                (
                    "equities/bars/daily?date=2024-01-04",
                    json!({"data": [bar("2024-01-04", "72030", 100.0)]}),
                ),
                (
                    "equities/bars/daily?date=2024-01-05",
                    json!({"data": [bar("2024-01-05", "72030", 101.0)]}),
                ),
                (
                    "equities/master?date=2024-01-04",
                    json!({"data": [master("2024-01-04", "72030")]}),
                ),
                (
                    "equities/master?date=2024-01-05",
                    json!({"data": [master("2024-01-05", "72030")]}),
                ),
            ])
        };
        let boj = Mock::start(HashMap::new());
        let queue = Queue::new(root);
        // A fetch confirmed on the screen does not write the store.
        let jquants = Mock::start(days("2024-01-04"));
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-04"),
                day("2024-01-04"),
                Origin::Confirm,
            )
            .unwrap();
        let task = run_one(&queue, root, &providers(&jquants, &boj));
        assert_eq!(task.state, State::Completed);
        assert!(!root.join("derived").exists());
        // A Paper Trading of the saved Strategy from the first day: advanced by the
        // compute only.
        let tradings = qrp_strategy::TradingStore::new(root);
        tradings
            .create(|id| qrp_strategy::TradingDefinition {
                trading_id: id.to_owned(),
                strategy_id: "s1".into(),
                version: 1,
                parameters: serde_json::Map::new(),
                from: "2024-01-04".into(),
                initial_cash: "100000".into(),
                commission_rate: 0.0,
                slippage_bps: 0.0,
                provider: Default::default(),
                settings: qrp_strategy::SettingsRecord {
                    target_gross_budget_jpy: 1_000_000,
                    minimum_purchasable_lots: 1,
                    withholding_tax: false,
                    budget_follows_cash: false,
                    max_positions: None,
                    add_buy: None,
                    reserve_ratio: None,
                    position_budget: None,
                    account_spec: None,
                },
                created_at: "2024-01-04T10:00:00Z".into(),
            })
            .unwrap();
        assert!(tradings.journal("t1").unwrap().is_empty());
        // The same definition as an operation on a virtual account: advanced by the compute
        // too, and the evening report ranks it.
        let operations = qrp_strategy::OperationStore::new(root);
        operations
            .create(|id| qrp_strategy::OperationDefinition {
                operation_id: id.to_owned(),
                name: None,
                strategy_id: "s1".into(),
                version: 1,
                parameters: serde_json::Map::new(),
                from: "2024-01-04".into(),
                account: qrp_strategy::OperationAccount {
                    kind: qrp_strategy::AccountKind::Virtual,
                    account_id: None,
                    initial_cash: "100000".into(),
                },
                commission_rate: 0.0,
                slippage_bps: 0.0,
                provider: Default::default(),
                settings: qrp_strategy::SettingsRecord {
                    target_gross_budget_jpy: 1_000_000,
                    minimum_purchasable_lots: 1,
                    withholding_tax: false,
                    budget_follows_cash: false,
                    max_positions: None,
                    add_buy: None,
                    reserve_ratio: None,
                    position_budget: None,
                    account_spec: None,
                },
                budget_jpy: "100000".into(),
                reinvest: true,
                priority: 1,
                created_at: "2024-01-04T10:00:00Z".into(),
            })
            .unwrap();
        assert!(operations.journal("o1").unwrap().is_empty());
        // The daily fetch's task publishes the day and computes nothing.
        let jquants = Mock::start(days("2024-01-05"));
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-05"),
                day("2024-01-05"),
                Origin::Daily,
            )
            .unwrap();
        let task = run_one(&queue, root, &providers(&jquants, &boj));
        assert_eq!(task.state, State::Completed);
        assert!(!root.join("derived").exists());
        assert!(tradings.journal("t1").unwrap().is_empty());
        // The compute: not before the night after the day, and only with the daily fetch
        // enabled; then once.
        let previews = Previews::new(qrp_data::schedule::Scheduler::new(1));
        // Nothing is configured in a test data root, so nothing is sent.
        let notifier = Notifier::at("http://127.0.0.1:9/", None);
        let night =
            |date: &str, hour: i64| i64::from(day(date).0) * 86_400 + hour * 3600 - 9 * 3600;
        let compute = |now| crate::compute::tick(root, &previews, "test", &notifier, now).unwrap();
        assert_eq!(
            compute(night("2024-01-06", 1)),
            None,
            "the daily fetch is off"
        );
        crate::setup::write_daily(
            root,
            &crate::setup::Daily {
                enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(compute(night("2024-01-06", 0)), None, "before the hour");
        let run = compute(night("2024-01-06", 1)).unwrap();
        assert_eq!(
            (run.day, run.outcome.as_str(), run.attempts),
            (day("2024-01-05"), "DONE", 1)
        );
        assert_eq!(compute(night("2024-01-06", 2)), None, "once");
        assert_eq!(
            crate::setup::daily(root)
                .unwrap()
                .compute
                .map(|run| run.day),
            Some(day("2024-01-05"))
        );
        let nodes: Vec<_> = fs::read_dir(root.join("derived/nodes")).unwrap().collect();
        assert_eq!(nodes.len(), 1, "cumulative_max(s.close) of both roles");
        let manifest: Value = serde_json::from_slice(
            &fs::read(nodes[0].as_ref().unwrap().path().join("manifest.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest["valid_through"], "2024-01-05");
        let journal = tradings.journal("t1").unwrap();
        let days: Vec<(&str, &str)> = journal
            .iter()
            .map(|e| (e.day.as_str(), e.build_id.as_str()))
            .collect();
        assert_eq!(days, vec![("2024-01-05", "test")]);
        let operation_days: Vec<(String, String)> = operations
            .journal("o1")
            .unwrap()
            .into_iter()
            .map(|e| (e.day, e.build_id))
            .collect();
        assert_eq!(
            operation_days,
            vec![("2024-01-05".to_owned(), "test".to_owned())]
        );
        // Then the day's report, kept once (nothing is configured to send it to).
        let report: Value =
            serde_json::from_slice(&fs::read(root.join("reports/2024-01-05.json")).unwrap())
                .unwrap();
        let text = report["text"].as_str().unwrap();
        assert!(
            text.starts_with("QuantsDig 夕方のレポート 2024-01-05（金）"),
            "{text}"
        );
        assert!(text.contains("1. o1 前日比 版1 10万"), "{text}");
        assert!(!text.contains("t1"), "{text}");
        assert_eq!(
            report["sent"],
            json!({"line": "NOT_CONFIGURED", "mail": "NOT_CONFIGURED"})
        );
    }

    #[test]
    fn the_compute_advances_a_trading_and_an_operation_whose_exit_held_reads_no_position() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        qrp_strategy::StrategyStore::new(root)
            .save(
                None,
                "前日比",
                &qrp_strategy::script::lift(&qrp_strategy::Definition {
                    chart_reads: Vec::new(),
                    exit_held: Some("s.close > 1000000".into()),
                    selection: None,
                    exit_signal: None,
                    exit_threshold: None,
                    declarations: "import primary jquants.equity.daily as s".into(),
                    filter: None,
                    entry: "linear_score(s.close/cumulative_max(s.close,start=\"2024-01-04T00:00:00+00:00\"),0.9,1)".into(),
                    exit: "s.close<0.98*cumulative_max(s.close,start=\"2024-01-04T00:00:00+00:00\")".into(),
                    exit1: None,
                    entry_threshold: qrp_strategy::Threshold::Value(0.4),
                    exit1_ratio: None,
                    exit_more_ratios: Vec::new(),
                }),
                "2026-10-21T00:00:00Z",
            )
            .unwrap();
        let days = |date: &str| {
            routes(&[
                (
                    &format!("markets/calendar?from={date}&to={date}"),
                    json!({"data": [{"Date": date, "HolDiv": "1"}]}),
                ),
                (
                    "equities/bars/daily?date=2024-01-04",
                    json!({"data": [bar("2024-01-04", "72030", 100.0)]}),
                ),
                (
                    "equities/bars/daily?date=2024-01-05",
                    json!({"data": [bar("2024-01-05", "72030", 101.0)]}),
                ),
                (
                    "equities/master?date=2024-01-04",
                    json!({"data": [master("2024-01-04", "72030")]}),
                ),
                (
                    "equities/master?date=2024-01-05",
                    json!({"data": [master("2024-01-05", "72030")]}),
                ),
            ])
        };
        let boj = Mock::start(HashMap::new());
        let queue = Queue::new(root);
        // A fetch confirmed on the screen does not write the store.
        let jquants = Mock::start(days("2024-01-04"));
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-04"),
                day("2024-01-04"),
                Origin::Confirm,
            )
            .unwrap();
        let task = run_one(&queue, root, &providers(&jquants, &boj));
        assert_eq!(task.state, State::Completed);
        assert!(!root.join("derived").exists());
        // A Paper Trading of the saved Strategy from the first day: advanced by the
        // compute only.
        let tradings = qrp_strategy::TradingStore::new(root);
        tradings
            .create(|id| qrp_strategy::TradingDefinition {
                trading_id: id.to_owned(),
                strategy_id: "s1".into(),
                version: 1,
                parameters: serde_json::Map::new(),
                from: "2024-01-04".into(),
                initial_cash: "100000".into(),
                commission_rate: 0.0,
                slippage_bps: 0.0,
                provider: Default::default(),
                settings: qrp_strategy::SettingsRecord {
                    target_gross_budget_jpy: 1_000_000,
                    minimum_purchasable_lots: 1,
                    withholding_tax: false,
                    budget_follows_cash: false,
                    max_positions: None,
                    add_buy: None,
                    reserve_ratio: None,
                    position_budget: None,
                    account_spec: None,
                },
                created_at: "2024-01-04T10:00:00Z".into(),
            })
            .unwrap();
        assert!(tradings.journal("t1").unwrap().is_empty());
        // The same definition as an operation on a virtual account: advanced by the compute
        // too, and the evening report ranks it.
        let operations = qrp_strategy::OperationStore::new(root);
        operations
            .create(|id| qrp_strategy::OperationDefinition {
                operation_id: id.to_owned(),
                name: None,
                strategy_id: "s1".into(),
                version: 1,
                parameters: serde_json::Map::new(),
                from: "2024-01-04".into(),
                account: qrp_strategy::OperationAccount {
                    kind: qrp_strategy::AccountKind::Virtual,
                    account_id: None,
                    initial_cash: "100000".into(),
                },
                commission_rate: 0.0,
                slippage_bps: 0.0,
                provider: Default::default(),
                settings: qrp_strategy::SettingsRecord {
                    target_gross_budget_jpy: 1_000_000,
                    minimum_purchasable_lots: 1,
                    withholding_tax: false,
                    budget_follows_cash: false,
                    max_positions: None,
                    add_buy: None,
                    reserve_ratio: None,
                    position_budget: None,
                    account_spec: None,
                },
                budget_jpy: "100000".into(),
                reinvest: true,
                priority: 1,
                created_at: "2024-01-04T10:00:00Z".into(),
            })
            .unwrap();
        assert!(operations.journal("o1").unwrap().is_empty());
        // The daily fetch's task publishes the day and computes nothing.
        let jquants = Mock::start(days("2024-01-05"));
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-05"),
                day("2024-01-05"),
                Origin::Daily,
            )
            .unwrap();
        let task = run_one(&queue, root, &providers(&jquants, &boj));
        assert_eq!(task.state, State::Completed);
        assert!(!root.join("derived").exists());
        assert!(tradings.journal("t1").unwrap().is_empty());
        // The compute: not before the night after the day, and only with the daily fetch
        // enabled; then once.
        let previews = Previews::new(qrp_data::schedule::Scheduler::new(1));
        // Nothing is configured in a test data root, so nothing is sent.
        let notifier = Notifier::at("http://127.0.0.1:9/", None);
        let night =
            |date: &str, hour: i64| i64::from(day(date).0) * 86_400 + hour * 3600 - 9 * 3600;
        let compute = |now| crate::compute::tick(root, &previews, "test", &notifier, now).unwrap();
        assert_eq!(
            compute(night("2024-01-06", 1)),
            None,
            "the daily fetch is off"
        );
        crate::setup::write_daily(
            root,
            &crate::setup::Daily {
                enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(compute(night("2024-01-06", 0)), None, "before the hour");
        let run = compute(night("2024-01-06", 1)).unwrap();
        assert_eq!(
            (run.day, run.outcome.as_str(), run.attempts),
            (day("2024-01-05"), "DONE", 1)
        );
        // The Trading and the operation held one instrument on the last day: the held Exit
        // (a term of the market beside the Exit of the market) was decided for it.
        assert!(!tradings.journal("t1").unwrap().is_empty());
        assert!(!operations.journal("o1").unwrap().is_empty());
    }

    #[test]
    fn failures_are_fixed_codes_and_only_429_is_retried_a_bounded_number_of_times() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut limited = HashMap::new();
        limited.insert(
            "markets/calendar?from=2024-01-04&to=2024-01-04".to_owned(),
            vec![(429, "slow down".to_owned())],
        );
        let jquants = Mock::start(limited);
        let boj = Mock::start(HashMap::new());
        let queue = Queue::new(root);
        let providers = providers(&jquants, &boj);
        let enqueue = |source| {
            queue
                .enqueue(
                    source,
                    day("2024-01-04"),
                    day("2024-01-04"),
                    Origin::Confirm,
                )
                .unwrap()
        };

        enqueue(Source::Jquants);
        let task = run_one(&queue, root, &providers);
        assert_eq!(task.state, State::Failed);
        assert_eq!(task.reason.as_deref(), Some("JQUANTS_CREDENTIAL_MISSING"));

        write_credential(root, "jquants", 0o644);
        enqueue(Source::Jquants);
        let task = run_one(&queue, root, &providers);
        assert_eq!(
            task.reason.as_deref(),
            Some("JQUANTS_CREDENTIAL_NOT_PRIVATE")
        );
        assert!(jquants.requests().is_empty());

        write_credential(root, "jquants", 0o600);
        enqueue(Source::Jquants);
        let task = run_one(&queue, root, &providers);
        // A 429 is sent again 3 times, then the task fails; the Worker does not run it again.
        assert_eq!(task.reason.as_deref(), Some("JQUANTS_HTTP_429"));
        assert_eq!(jquants.requests().len(), 4);
        // Where the requests' time went is counted per endpoint, and begins anew when taken.
        let spent = providers.jquants.take_spent();
        let calendar = spent["markets/calendar"];
        assert_eq!((calendar.requests, calendar.rate_limited), (4, 4));
        assert_eq!(crate::fetch::spent_in_all(&spent).requests, 4);
        assert!(providers.jquants.take_spent().is_empty());
        assert!(!run_next(&queue, root, &providers).unwrap());
        assert_eq!(jquants.requests().len(), 4);

        fs::write(root.join("credentials/jquants-rate-limit"), "0\n").unwrap();
        enqueue(Source::Jquants);
        let task = run_one(&queue, root, &providers);
        assert_eq!(task.reason.as_deref(), Some("JQUANTS_RATE_LIMIT_INVALID"));
        assert_eq!(jquants.requests().len(), 4);

        enqueue(Source::Boj);
        let task = run_one(&queue, root, &providers);
        assert_eq!(task.reason.as_deref(), Some("BOJ_HTTP_404"));
        // A task of the retired FRED source fails without a request.
        enqueue(Source::Fred);
        let task = run_one(&queue, root, &providers);
        assert_eq!(task.reason.as_deref(), Some(crate::queue::RETIRED));
        // The key never reaches a reason.
        assert!(
            queue.tasks().unwrap().iter().all(|t| !t
                .reason
                .as_deref()
                .unwrap_or_default()
                .contains("secret"))
        );
    }

    /// A session without any priced row (data.md §4.2): while no later session has priced
    /// rows the source has not told the day yet, and the task fails; once a later session
    /// has them (in the task, or held already) it was a session without trading, and the
    /// task is complete.
    #[test]
    fn a_day_without_prices_is_not_published_and_fails_the_task_only_when_it_is_the_last() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let null_bar = |date: &str| {
            json!({"Date": date, "Code": "72030", "O": null, "H": null,
                   "L": null, "C": null, "Vo": null, "AdjFactor": 1.0})
        };
        let open = |date: &str| json!({"Date": date, "HolDiv": "1"});
        let jquants = Mock::start(routes(&[
            (
                "markets/calendar?from=2024-01-04&to=2024-01-05",
                json!({"data": [open("2024-01-04"), open("2024-01-05")]}),
            ),
            (
                "markets/calendar?from=2024-01-04&to=2024-01-04",
                json!({"data": [open("2024-01-04")]}),
            ),
            (
                "markets/calendar?from=2024-01-05&to=2024-01-05",
                json!({"data": [open("2024-01-05")]}),
            ),
            (
                "equities/bars/daily?date=2024-01-04",
                json!({"data": [null_bar("2024-01-04")]}),
            ),
            (
                "equities/bars/daily?date=2024-01-05",
                json!({"data": [bar("2024-01-05", "72030", 101.0)]}),
            ),
            (
                "equities/master?date=2024-01-05",
                json!({"data": [master("2024-01-05", "72030")]}),
            ),
        ]));
        let boj = Mock::start(HashMap::new());
        let queue = Queue::new(root);
        let providers = providers(&jquants, &boj);
        let run = |from: &str, to: &str| {
            queue
                .enqueue(Source::Jquants, day(from), day(to), Origin::Confirm)
                .unwrap();
            run_one(&queue, root, &providers)
        };
        let (from, to) = (day("2024-01-04"), day("2024-01-05"));

        // The last session of the period, and nothing held after it: not told yet.
        let task = run("2024-01-04", "2024-01-04");
        assert_eq!(task.state, State::Failed);
        assert_eq!(task.reason.as_deref(), Some("JQUANTS_DAILY_NOT_AVAILABLE"));
        assert_eq!(task.progress, Progress::steps(1, 1));
        assert_eq!(task.completed_through, None);
        let resumed = queue.resume(task.id).unwrap().unwrap();
        assert_eq!((resumed.from, resumed.to), (from, from));
        assert_eq!(resumed.origin, Origin::Resume);
        assert_eq!(queue.resume(task.id).unwrap(), Err(Refusal::State));
        assert!(queue.cancel(resumed.id).unwrap().is_ok());

        // A priced session follows it in the task: a session without trading.
        let task = run("2024-01-04", "2024-01-05");
        assert_eq!((task.state, task.reason.clone()), (State::Completed, None));
        assert_eq!(task.progress, Progress::steps(2, 2));
        assert_eq!(task.completed_through, Some(to));
        let view = DataPlane::new(root).open_view().unwrap();
        let rows = |chunks: qrp_data::Selection| chunks.chunks(0).map(|c| c.len()).sum::<usize>();
        assert_eq!(rows(view.source_null_ohlc(&["JP_7203"], from, to)), 0);
        assert_eq!(rows(view.daily_market(&["JP_7203"], from, to)), 1);
        drop(view);

        // A priced day after it is held already (a fetch of an earlier period): the same.
        let task = run("2024-01-04", "2024-01-04");
        assert_eq!((task.state, task.reason), (State::Completed, None));
        assert_eq!(task.completed_through, Some(from));
    }

    #[test]
    fn progress_is_recorded_and_a_cancelled_task_stops_at_the_next_step() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let jquants = Mock::start(routes(&[
            (
                "markets/calendar?from=2024-01-04&to=2024-01-05",
                json!({"data": [
                    {"Date": "2024-01-04", "HolDiv": "1"},
                    {"Date": "2024-01-05", "HolDiv": "1"},
                ]}),
            ),
            (
                "equities/bars/daily?date=2024-01-04",
                json!({"data": [bar("2024-01-04", "72030", 100.0)]}),
            ),
            (
                "equities/bars/daily?date=2024-01-05",
                json!({"data": [bar("2024-01-05", "72030", 101.0)]}),
            ),
            (
                "equities/master?date=2024-01-04",
                json!({"data": [master("2024-01-04", "72030")]}),
            ),
            (
                "equities/master?date=2024-01-05",
                json!({"data": [master("2024-01-05", "72030")]}),
            ),
        ]));
        let boj = Mock::start(HashMap::new());
        let queue = Queue::new(root);
        let providers = providers(&jquants, &boj);
        let (from, to) = (day("2024-01-04"), day("2024-01-05"));

        queue
            .enqueue(Source::Jquants, from, to, Origin::Confirm)
            .unwrap();
        let task = run_one(&queue, root, &providers);
        assert_eq!(task.state, State::Completed);
        assert_eq!(task.progress, Progress::steps(2, 2));
        assert_eq!(task.completed_through, Some(to));
        assert!(task.finished_at.is_some());
        assert_eq!(queue.cancel(task.id).unwrap(), Err(Refusal::State));
        assert_eq!(queue.resume(task.id).unwrap(), Err(Refusal::State));

        // A QUEUED task is cancelled at once and never runs.
        let queued = queue
            .enqueue(Source::Jquants, from, to, Origin::Confirm)
            .unwrap();
        let cancelled = queue.cancel(queued.id).unwrap().unwrap();
        assert_eq!(
            (cancelled.state, cancelled.reason.as_deref()),
            (State::Failed, Some(INTERRUPTED))
        );
        assert!(!run_next(&queue, root, &providers).unwrap());

        // A RUNNING task the screen asked to stop ends at its next report.
        let requests = jquants.requests().len();
        let running = queue
            .enqueue(Source::Jquants, from, to, Origin::Confirm)
            .unwrap();
        let mut tasks = queue.tasks().unwrap();
        // As if the screen's cancel came right after the Worker claimed it.
        tasks.last_mut().unwrap().cancel_requested = true;
        fs::write(
            root.join("queue.json"),
            serde_json::to_vec(&json!({ "tasks": tasks })).unwrap(),
        )
        .unwrap();
        let stopped = run_one(&queue, root, &providers);
        assert_eq!(stopped.id, running.id);
        assert_eq!(
            (stopped.state, stopped.reason.as_deref()),
            (State::Failed, Some(INTERRUPTED))
        );
        // Only the calendar and TOPIX were requested before the first report stopped it.
        assert_eq!(jquants.requests().len(), requests + 2);
        let resumed = queue.resume(stopped.id).unwrap().unwrap();
        assert_eq!((resumed.from, resumed.to), (from, to));
    }

    #[test]
    fn a_wait_for_a_429_resend_is_in_the_progress_until_the_request_is_sent_again() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        let mut jquants_routes = routes(&[
            (
                "markets/calendar?from=2024-01-04&to=2024-01-04",
                json!({"data": [{"Date": "2024-01-04", "HolDiv": "1"}]}),
            ),
            (
                "equities/bars/daily?date=2024-01-04",
                json!({"data": [bar("2024-01-04", "72030", 100.0)]}),
            ),
            (
                "equities/master?date=2024-01-04",
                json!({"data": [master("2024-01-04", "72030")]}),
            ),
        ]);
        for key in [
            "markets/calendar?from=2024-01-04&to=2024-01-04",
            "equities/bars/daily?date=2024-01-04",
        ] {
            let answers = jquants_routes.get_mut(key).unwrap();
            answers.insert(0, (429, "slow down".to_owned()));
        }
        let jquants = Mock::start(jquants_routes);
        let boj = Mock::start(HashMap::new());
        let queue = Queue::new(root);
        let providers = providers(&jquants, &boj);
        let at = day("2024-01-04");
        queue
            .enqueue(Source::Jquants, at, at, Origin::Confirm)
            .unwrap();
        let task = queue.claim().unwrap().unwrap();

        // What the screen reads from the Queue after each report of the Worker.
        let mut seen = Vec::new();
        let mut report = |progress, completed_through| {
            assert!(!queue.report(task.id, progress, completed_through).unwrap());
            let tasks = serde_json::to_value(queue.tasks().unwrap()).unwrap();
            seen.push(tasks[0]["progress"].clone());
            Ok(())
        };
        let outcome = fetch::run(
            root,
            providers.of(Source::Jquants),
            Source::Jquants,
            at,
            at,
            &mut report,
        );
        assert_eq!(outcome, Ok(()));
        // The test provider waits 0 seconds; the Service's J-Quants provider waits 60.
        let wait = json!({"retry": 1, "retries": 3, "seconds": 0});
        assert_eq!(
            seen,
            [
                json!({"done": 0, "total": 0, "rate_limit_wait": wait}),
                json!({"done": 0, "total": 0}),
                json!({"done": 0, "total": 1}),
                json!({"done": 0, "total": 1, "rate_limit_wait": wait}),
                json!({"done": 0, "total": 1}),
                json!({"done": 1, "total": 1}),
            ]
        );

        // A task the screen stops during the wait ends without sending the request again.
        let limited = Mock::start(HashMap::from([(
            "markets/calendar?from=2024-01-04&to=2024-01-04".to_owned(),
            vec![(429, "slow down".to_owned())],
        )]));
        let providers = super::Providers {
            jquants: crate::fetch::Provider::at(Source::Jquants, &limited.base),
            boj: crate::fetch::Provider::at(Source::Boj, &boj.base),
            jpx: crate::fetch::Provider::jpx_at(crate::fetch::DEAD),
        };
        queue
            .enqueue(Source::Jquants, at, at, Origin::Confirm)
            .unwrap();
        let running = queue.claim().unwrap().unwrap();
        let mut report = |progress: Progress, completed_through| {
            if progress.rate_limit_wait.is_some() {
                queue.cancel(running.id).unwrap().unwrap();
            }
            match queue.report(running.id, progress, completed_through) {
                Ok(false) => Ok(()),
                _ => Err(INTERRUPTED.to_owned()),
            }
        };
        let outcome = fetch::run(
            root,
            providers.of(Source::Jquants),
            Source::Jquants,
            at,
            at,
            &mut report,
        );
        assert_eq!(outcome, Err(INTERRUPTED.to_owned()));
        assert_eq!(limited.requests().len(), 1);
        // The ended task no longer says it waits.
        queue.finish(running.id, outcome).unwrap();
        let stopped = queue.tasks().unwrap().pop().unwrap();
        assert_eq!(stopped.progress, Progress::steps(0, 0));
    }

    #[test]
    fn a_panic_of_one_advance_stops_that_one_and_not_the_others_the_report_or_the_next_day() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_credential(root, "jquants", 0o600);
        qrp_strategy::StrategyStore::new(root)
            .save(
                None,
                "前日比",
                &qrp_strategy::script::lift(&qrp_strategy::Definition {
                    chart_reads: Vec::new(),
                    exit_held: None,
                    selection: None,
                    exit_signal: None,
                    exit_threshold: None,
                    declarations: "import primary jquants.equity.daily as s".into(),
                    filter: None,
                    entry: "linear_score(s.close/cumulative_max(s.close,start=\"2024-01-04T00:00:00+00:00\"),0.9,1)".into(),
                    exit: "s.close<0.98*cumulative_max(s.close,start=\"2024-01-04T00:00:00+00:00\")".into(),
                    exit1: None,
                    entry_threshold: qrp_strategy::Threshold::Value(0.4),
                    exit1_ratio: None,
                    exit_more_ratios: Vec::new(),
                }),
                "2026-10-21T00:00:00Z",
            )
            .unwrap();
        let days = |date: &str| {
            routes(&[
                (
                    &format!("markets/calendar?from={date}&to={date}"),
                    json!({"data": [{"Date": date, "HolDiv": "1"}]}),
                ),
                (
                    "equities/bars/daily?date=2024-01-04",
                    json!({"data": [bar("2024-01-04", "72030", 100.0)]}),
                ),
                (
                    "equities/bars/daily?date=2024-01-05",
                    json!({"data": [bar("2024-01-05", "72030", 101.0)]}),
                ),
                (
                    "equities/master?date=2024-01-04",
                    json!({"data": [master("2024-01-04", "72030")]}),
                ),
                (
                    "equities/master?date=2024-01-05",
                    json!({"data": [master("2024-01-05", "72030")]}),
                ),
                (
                    "markets/calendar?from=2024-01-06&to=2024-01-09",
                    json!({"data": [
                        {"Date": "2024-01-06", "HolDiv": "0"},
                        {"Date": "2024-01-07", "HolDiv": "0"},
                        {"Date": "2024-01-08", "HolDiv": "0"},
                        {"Date": "2024-01-09", "HolDiv": "1"},
                    ]}),
                ),
                (
                    "equities/bars/daily?date=2024-01-09",
                    json!({"data": [bar("2024-01-09", "72030", 102.0)]}),
                ),
                (
                    "equities/master?date=2024-01-09",
                    json!({"data": [master("2024-01-09", "72030")]}),
                ),
            ])
        };
        let boj = Mock::start(HashMap::new());
        let queue = Queue::new(root);
        // A fetch confirmed on the screen does not write the store.
        let jquants = Mock::start(days("2024-01-04"));
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-04"),
                day("2024-01-04"),
                Origin::Confirm,
            )
            .unwrap();
        let task = run_one(&queue, root, &providers(&jquants, &boj));
        assert_eq!(task.state, State::Completed);
        assert!(!root.join("derived").exists());
        // A Paper Trading of the saved Strategy from the first day: advanced by the
        // compute only.
        let tradings = qrp_strategy::TradingStore::new(root);
        for _ in 0..2 {
            tradings
                .create(|id| qrp_strategy::TradingDefinition {
                    trading_id: id.to_owned(),
                    strategy_id: "s1".into(),
                    version: 1,
                    parameters: serde_json::Map::new(),
                    from: "2024-01-04".into(),
                    initial_cash: "100000".into(),
                    commission_rate: 0.0,
                    slippage_bps: 0.0,
                    provider: Default::default(),
                    settings: qrp_strategy::SettingsRecord {
                        target_gross_budget_jpy: 1_000_000,
                        minimum_purchasable_lots: 1,
                        withholding_tax: false,
                        budget_follows_cash: false,
                        max_positions: None,
                        add_buy: None,
                        reserve_ratio: None,
                        position_budget: None,
                        account_spec: None,
                    },
                    created_at: "2024-01-04T10:00:00Z".into(),
                })
                .unwrap();
        }
        assert!(tradings.journal("t1").unwrap().is_empty());
        // The same definition as an operation on a virtual account: advanced by the compute
        // too, and the evening report ranks it.
        let operations = qrp_strategy::OperationStore::new(root);
        for n in 0..4 {
            operations
                .create(|id| qrp_strategy::OperationDefinition {
                    operation_id: id.to_owned(),
                    name: None,
                    strategy_id: "s1".into(),
                    version: 1,
                    parameters: serde_json::Map::new(),
                    from: "2024-01-04".into(),
                    account: qrp_strategy::OperationAccount {
                        // The fourth is bound to an account: its night writes the next orders.
                        kind: if n == 3 {
                            qrp_strategy::AccountKind::Bound
                        } else {
                            qrp_strategy::AccountKind::Virtual
                        },
                        account_id: (n == 3).then(|| "A1".to_owned()),
                        initial_cash: "100000".into(),
                    },
                    commission_rate: 0.0,
                    slippage_bps: 0.0,
                    provider: Default::default(),
                    settings: qrp_strategy::SettingsRecord {
                        target_gross_budget_jpy: 1_000_000,
                        minimum_purchasable_lots: 1,
                        withholding_tax: false,
                        budget_follows_cash: false,
                        max_positions: None,
                        add_buy: None,
                        reserve_ratio: None,
                        position_budget: None,
                        account_spec: None,
                    },
                    budget_jpy: "100000".into(),
                    reinvest: true,
                    priority: 1,
                    created_at: "2024-01-04T10:00:00Z".into(),
                })
                .unwrap();
        }
        assert!(operations.journal("o1").unwrap().is_empty());
        // The daily fetch's task publishes the day and computes nothing.
        let jquants = Mock::start(days("2024-01-05"));
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-05"),
                day("2024-01-05"),
                Origin::Daily,
            )
            .unwrap();
        let task = run_one(&queue, root, &providers(&jquants, &boj));
        assert_eq!(task.state, State::Completed);
        assert!(!root.join("derived").exists());
        assert!(tradings.journal("t1").unwrap().is_empty());
        // t1 and o1 panic inside their day loops, o2 before its advance begins; t2 and o3 are fine.
        use qrp_strategy::{PanicAt, inject_panic};
        inject_panic(root, "t1", PanicAt::DayLoop, true);
        inject_panic(root, "o1", PanicAt::DayLoop, true);
        inject_panic(root, "o2", PanicAt::BeforeAdvance, true);
        // o4 writes its day and then panics while it writes the orders of the night.
        inject_panic(root, "o4", PanicAt::ProposeOrders, true);
        // The compute: not before the night after the day, and only with the daily fetch
        // enabled; then once.
        let previews = Previews::new(qrp_data::schedule::Scheduler::new(1));
        // Nothing is configured in a test data root, so nothing is sent.
        let notifier = Notifier::at("http://127.0.0.1:9/", None);
        let night =
            |date: &str, hour: i64| i64::from(day(date).0) * 86_400 + hour * 3600 - 9 * 3600;
        let compute = |now| crate::compute::tick(root, &previews, "test", &notifier, now).unwrap();
        assert_eq!(
            compute(night("2024-01-06", 1)),
            None,
            "the daily fetch is off"
        );
        crate::setup::write_daily(
            root,
            &crate::setup::Daily {
                enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(compute(night("2024-01-06", 0)), None, "before the hour");
        let run = compute(night("2024-01-06", 1)).unwrap();
        assert_eq!(
            (run.day, run.outcome.as_str(), run.attempts),
            (day("2024-01-05"), "DONE", 1)
        );
        // The compute went to its end and recorded the day: the failing ones did not stop it.
        // The others advanced, and the evening report of the day was made.
        assert!(tradings.journal("t1").unwrap().is_empty());
        assert!(!tradings.journal("t2").unwrap().is_empty());
        assert!(operations.journal("o1").unwrap().is_empty());
        assert!(operations.journal("o2").unwrap().is_empty());
        assert!(!operations.journal("o3").unwrap().is_empty());
        assert!(root.join("reports").join("2024-01-05.json").exists());
        // The operation that panicked in its day loop says so as any other stop of its advance
        // does: its state, the code and the panic's words, no day without BUYs made of it.
        let notice = qrp_strategy::operation_notice(&operations, "o1")
            .unwrap()
            .unwrap();
        let stop = notice.stop.unwrap();
        assert_eq!(stop.code, qrp_strategy::ADVANCE_INTERNAL);
        assert!(
            stop.message.contains("injected panic of o1"),
            "{}",
            stop.message
        );
        assert_eq!((stop.day, stop.last_success_day), (None, None));
        assert!(notice.degraded.is_empty());
        assert!(
            qrp_strategy::operation_notice(&operations, "o3")
                .unwrap()
                .is_none()
        );
        // An advance that panicked outside the day loop says so as well (the state was `ok`
        // or none before).
        let stop = qrp_strategy::operation_notice(&operations, "o2")
            .unwrap()
            .unwrap()
            .stop
            .unwrap();
        assert_eq!(stop.code, qrp_strategy::ADVANCE_INTERNAL);
        // The day of o4 is recorded, its orders are not written, and it says so: the state is
        // not `ok` for a night that gave no exit proposals of what it holds.
        assert!(!operations.journal("o4").unwrap().is_empty());
        assert!(operations.ledger("o4").unwrap().is_empty());
        let stop = qrp_strategy::operation_notice(&operations, "o4")
            .unwrap()
            .unwrap()
            .stop
            .unwrap();
        assert_eq!(stop.code, qrp_strategy::ADVANCE_INTERNAL);
        assert!(stop.message.contains("注文案"), "{}", stop.message);
        assert_eq!(stop.last_success_day.as_deref(), Some("2024-01-05"));
        // The next day: the thread of the scheduler would be there, and the same advances run
        // once their fault is gone, from the day they stopped at.
        inject_panic(root, "t1", PanicAt::DayLoop, false);
        inject_panic(root, "o1", PanicAt::DayLoop, false);
        inject_panic(root, "o2", PanicAt::BeforeAdvance, false);
        inject_panic(root, "o4", PanicAt::ProposeOrders, false);
        let jquants = Mock::start(days("2024-01-09"));
        queue
            .enqueue(
                Source::Jquants,
                day("2024-01-06"),
                day("2024-01-09"),
                Origin::Daily,
            )
            .unwrap();
        let task = run_one(&queue, root, &providers(&jquants, &boj));
        assert_eq!(task.state, State::Completed);
        let run = compute(night("2024-01-10", 1)).unwrap();
        assert_eq!(
            (run.day, run.outcome.as_str(), run.attempts),
            (day("2024-01-09"), "DONE", 1)
        );
        assert!(!tradings.journal("t1").unwrap().is_empty());
        assert!(!operations.journal("o1").unwrap().is_empty());
        assert!(!operations.journal("o2").unwrap().is_empty());
        // Every notice is gone with its fault: the next advance that gets through writes `ok`.
        for id in ["o1", "o2", "o3", "o4"] {
            assert!(
                qrp_strategy::operation_notice(&operations, id)
                    .unwrap()
                    .is_none(),
                "{id}"
            );
        }
    }
}
