//! The made-up daily catch of 旧番号 1502 taken in with the Service stopped and started between
//! the intakes (旧番号 1712, 旧番号 1502): the progress of the dataset is written the way the hub writes
//! `state.json` and read back the way it reads it ([`progress_after_a_restart`]), and the
//! provider process is started again for every intake.
//!
//! `story_test.rs` keeps the progress in memory from the first intake to the last; that is
//! the run these are compared with (and that one is compared with the table, so what is
//! equal to it is equal to the table). The rows of the table are the ones of
//! `examples/provider-series/story.json`; synthetic values only.
//!
//! What is checked:
//! - every intake after a restart (the border between the past and the ordinary rows, the
//!   correction, the two rows of one answer for one period, the row that says again what is
//!   shown, the cursor and `caught_up`): the same counts, the same rows, and the same view at
//!   every half hour as the run that is not stopped;
//! - intakes that did not happen (the Service was off): what is shown follows the rule of
//!   data.md 4.23 (a row is read from the later of its publication and its intake);
//! - the progress of an intake not kept (the rows are written, the Service stops before it
//!   writes `state.json`, or cannot write it, and the next intake asks again). Two of these
//!   differ from the run that is not stopped; they are `#[ignore]` with the expected
//!   behaviour, and the Issue says what they are.

use std::collections::BTreeMap;

use qrp_data::{DataPlane, View};
use serde_json::{Value, json};

use super::story_test::{Counts, DAY, ENTITY, MINUTE, day, jst, open, shown};
use super::{Progress, Request, fetch, resolve};
use crate::provider_hub::progress_after_a_restart;
use qrp_provider::{Manifest, Options, Session};

pub(super) fn relation() -> String {
    let session = open(jst("03-02 09:00"));
    let request = json!({"id": "catch.d1"});
    resolve(
        "story",
        &session.spec(),
        &Request::read(&request).ok().unwrap(),
    )
    .ok()
    .unwrap()
    .declaration
    .relation()
}

/// One fetch (one batch) at `at`, with the provider's own time `at`; what it says and the
/// progress after it.
pub(super) fn once(plane: &DataPlane, progress: &Progress, at: i64) -> (Counts, Progress, bool) {
    let session = open(at);
    let request = json!({"id": "catch.d1"});
    let resolved = resolve(
        "story",
        &session.spec(),
        &Request::read(&request).ok().unwrap(),
    )
    .ok()
    .unwrap();
    let batch = match fetch(&session, plane, &resolved, progress, at) {
        Ok(batch) => batch,
        Err(super::Failure::Call(error)) => panic!("call: {error:?}"),
        Err(super::Failure::BadAnswer(what)) => panic!("bad answer: {what}"),
        Err(super::Failure::Refused(code)) => panic!("refused: {code}"),
        Err(super::Failure::Data(what)) => panic!("data: {what}"),
    };
    let count = |key: &str| batch.answer[key].as_u64().unwrap();
    (
        Counts {
            rows: count("rows"),
            same: count("same"),
            held: count("held"),
        },
        batch.progress.unwrap(),
        batch.answer["done"] == json!(true),
    )
}

/// How many rows the relation holds, whatever they show.
fn stored(view: &View, relation: &str) -> usize {
    view.declared(relation)
        .map_or(0, |d| d.all().iter().map(|chunk| chunk.len()).sum())
}

/// What the relation shows at every half hour from 02-26 to 03-12.
fn trail(view: &View, relation: &str) -> Vec<(i64, BTreeMap<i64, f64>)> {
    let begin = jst("02-26 00:00");
    (0..(16 * 48))
        .map(|i| {
            let at = begin + i * 30 * MINUTE;
            (at, shown(view, relation, at))
        })
        .collect()
}

pub(super) const INTAKES: [&str; 10] = [
    "03-02 09:00",
    "03-02 17:30",
    "03-03 17:30",
    "03-04 17:30",
    "03-05 17:30",
    "03-06 17:30",
    "03-07 17:30",
    "03-08 17:30",
    "03-09 17:30",
    "03-10 17:30",
];

/// All the intakes of the story; `lose` are the ones whose progress is not kept (rows written,
/// progress as before); `restart`: the progress goes through the saved file between intakes.
/// Gives the counts of each intake, the progress at the end, the number of rows stored and
/// what is shown every half hour.
struct Run {
    counts: Vec<(u64, u64, u64)>,
    progress: Progress,
    stored: usize,
    trail: Vec<(i64, BTreeMap<i64, f64>)>,
    /// What a person asking of the relation is told: the rows counted by the catalog, the rows
    /// listed by a question with no `as_of` (their total and their number), and the end of the
    /// span the rows are usable in.
    told: (Value, Value, usize, Value),
}

fn told(view: &View) -> (Value, Value, usize, Value) {
    let ask = |query: Value| {
        qrp_qql::series::run(view, &qrp_qql::series::compile(&query).unwrap()).unwrap()
    };
    let catalog = ask(json!({"kind": "series_catalog"}));
    let listed = ask(json!({"kind": "series_rows", "relation": relation(),
        "entity": ENTITY, "limit": 5000}));
    (
        catalog["relations"][0]["rows"].clone(),
        listed["total"].clone(),
        listed["rows"].as_array().unwrap().len(),
        catalog["relations"][0]["usable_span"].clone(),
    )
}

fn run(intakes: &[&str], lose: &[usize], restart: bool) -> Run {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut progress = Progress::default();
    let mut counts = Vec::new();
    for (n, text) in intakes.iter().enumerate() {
        let (done, next, _) = once(&plane, &progress, jst(text));
        counts.push((done.rows, done.same, done.held));
        if !lose.contains(&n) {
            progress = if restart {
                progress_after_a_restart(&next)
            } else {
                next
            };
        }
    }
    let view = plane.open_view().unwrap();
    let relation = relation();
    Run {
        counts,
        progress,
        stored: stored(&view, &relation),
        trail: trail(&view, &relation),
        told: told(&view),
    }
}

/// The half hours at which the two runs show something different.
fn differing(a: &Run, b: &Run) -> Vec<i64> {
    a.trail
        .iter()
        .zip(&b.trail)
        .filter(|(x, y)| x.1 != y.1)
        .map(|(x, _)| x.0)
        .collect()
}

/// The intakes of the table: the first reaches what the source has said (the past), then one
/// each day at 17:30 JST.
#[test]
fn a_restart_between_every_intake_changes_nothing() {
    let straight = run(&INTAKES, &[], false);
    let restarted = run(&INTAKES, &[], true);
    // The counts of the table (r2 held, r9 the same): story_test.rs.
    assert_eq!(
        restarted.counts,
        [
            (2, 0, 1),
            (1, 0, 0),
            (0, 0, 0),
            (1, 0, 0),
            (3, 0, 0),
            (1, 1, 0),
            (0, 0, 0),
            (0, 0, 0),
            (0, 0, 0),
            (1, 0, 0)
        ],
        "{:?}",
        restarted.counts
    );
    assert_eq!(restarted.counts, straight.counts);
    assert_eq!(restarted.stored, straight.stored);
    // The cursor is the number of rows the provider had said (10), and the border is passed.
    assert_eq!(restarted.progress, straight.progress);
    assert!(restarted.progress.caught_up);
    assert_eq!(restarted.progress.cursor.as_deref(), Some("MTA="));
    assert_eq!(differing(&restarted, &straight), Vec::<i64>::new());
    // The grid really shows the story (not two empty trails): the last view of the table.
    let last = &restarted.trail.last().unwrap().1;
    let expected = [
        ("02-27", 80.0),
        ("03-02", 108.0),
        ("03-03", 120.0),
        ("03-04", 95.0),
        ("03-05", 110.0),
    ];
    assert_eq!(
        *last,
        expected
            .iter()
            .map(|(p, t)| (day(p), *t))
            .collect::<BTreeMap<_, _>>()
    );
}

/// The Service was off: the intakes of 03-03 to 03-09 did not happen. The row of a day is
/// read from the later of its publication and the intake (data.md 4.23), so nothing is
/// shown before the intake that took it, whatever its publication; with a restart before
/// the late intake or none, the same.
#[test]
fn intakes_that_did_not_happen_show_the_rows_from_the_late_intake() {
    let late = ["03-02 09:00", "03-02 17:30", "03-10 17:30"];
    let straight = run(&late, &[], false);
    let restarted = run(&late, &[], true);
    assert_eq!(restarted.counts, straight.counts);
    assert_eq!(restarted.stored, straight.stored);
    assert_eq!(differing(&restarted, &straight), Vec::<i64>::new());
    let at = |run: &Run, text: &str| {
        let wanted = jst(text);
        run.trail
            .iter()
            .rev()
            .find(|(time, _)| *time <= wanted)
            .unwrap()
            .1
            .clone()
    };
    let before: BTreeMap<i64, f64> = [("02-27", 80.0), ("03-02", 100.0)]
        .iter()
        .map(|(p, t)| (day(p), *t))
        .collect();
    // r4 (03-03, published 03-04 10:00), r5 (the correction) and the others are not shown
    // before the intake of 03-10 17:30, not even from their own publication.
    assert_eq!(at(&restarted, "03-09 18:00"), before);
    assert_eq!(at(&restarted, "03-10 17:00"), before);
    let after: BTreeMap<i64, f64> = [
        ("02-27", 80.0),
        ("03-02", 108.0),
        ("03-03", 120.0),
        ("03-04", 95.0),
        ("03-05", 110.0),
    ]
    .iter()
    .map(|(p, t)| (day(p), *t))
    .collect();
    assert_eq!(at(&restarted, "03-10 18:00"), after);
}

/// An intake whose progress is not kept, at an ordinary intake that shows no row twice: the
/// next intake asks again from the progress before, and the view is the same as without
/// the stop (the rows it says again are not added: counted `same`).
#[test]
fn an_intake_asked_again_after_the_progress_was_not_kept_shows_the_same() {
    let straight = run(&INTAKES, &[], false);
    for lost in [1usize, 5, 9] {
        let again = run(&INTAKES, &[lost], true);
        assert_eq!(
            differing(&again, &straight),
            Vec::<i64>::new(),
            "lost {lost}"
        );
        assert_eq!(again.stored, straight.stored, "lost {lost}");
    }
}

/// The page of the intake of 03-05 has three rows (the correction, and the two rows of one
/// answer for one period: 60 then 65). Asked again, each row is compared with what is shown at
/// that moment: 60 is not what is shown (65), so it is added, and then 65 is added: two rows
/// stored twice. What is shown does not change.
#[test]
fn an_intake_asked_again_adds_no_row() {
    let straight = run(&INTAKES, &[], false);
    // The intake with the page that says one period twice (60 and 65) is asked again once,
    // and then again and again, each time from the progress that was kept before it.
    for lose in [vec![4], vec![4, 5], vec![4, 5, 6], vec![4, 5, 6, 7]] {
        let again = run(&INTAKES, &lose, true);
        assert_eq!(
            differing(&again, &straight),
            Vec::<i64>::new(),
            "lost {lose:?}"
        );
        assert_eq!(again.stored, straight.stored, "lost {lose:?}");
        // The count of the catalog, the rows a question lists with their total, and the end
        // of the span are those of the run that was not stopped.
        assert_eq!(again.told, straight.told, "lost {lose:?}");
    }
}

/// The first intake wrote its rows and its progress was not kept (a stop between the rows and
/// `state.json`, or a `state.json` that could not be written): the next intake finds rows
/// and no progress, and its new rows are the ordinary ones (a row published at 17:00 and taken
/// at 17:30 is read from 17:30, as when nothing stopped).
#[test]
fn the_first_intake_not_kept_does_not_make_the_next_one_the_past() {
    let straight = run(&INTAKES, &[], false);
    let again = run(&INTAKES, &[0], true);
    assert_eq!(differing(&again, &straight), Vec::<i64>::new());
    // The row with no publication of the past (r2) stays shown at no time at all.
    assert!(
        again
            .trail
            .iter()
            .all(|(_, shown)| !shown.contains_key(&day("02-26")))
    );
    assert_eq!(again.stored, straight.stored);
}

// ---------------------------------------------------------------------------------------
// A past that comes in several fetches (a long history, one row to an answer, twenty answers
// to a fetch): the progress between the fetches is the cursor, with `caught_up` not yet set.
// ---------------------------------------------------------------------------------------

/// The series provider's own spec and process, answering from 50 daily rows (the periods of
/// 02-26 on, each published at 17:00 JST of its day with the day's tonnes `100 + n`) one row to
/// an answer, as many as `STORY_NOW` has published; the dataset's rate is lifted so that the
/// fetches do not wait. Written as a file beside the test.
const PAGED: &str = r#"
import base64, importlib.util, sys
from datetime import datetime, timedelta, timezone
spec_ = importlib.util.spec_from_file_location("series_provider", sys.argv[1])
series = importlib.util.module_from_spec(spec_)
spec_.loader.exec_module(series)
FIRST = datetime(2026, 2, 26, tzinfo=timezone.utc)
ROWS = 50

def published(n):
    return FIRST + timedelta(days=n, hours=8)  # 17:00 JST

def read_data(params):
    if params.get("dataset") != series.DATASET:
        raise series.Refusal("NOT_SUPPORTED", "no such dataset")
    first = 0
    if params.get("cursor") is not None:
        first = int(base64.b64decode(params["cursor"]).decode())
    now = series.source_now()
    known = sum(1 for n in range(ROWS) if published(n) <= now)
    rows = []
    if first < known:
        n = first
        rows.append({"entity": series.ENTITY, "period": (FIRST + timedelta(days=n)).strftime("%Y-%m-%d"),
                     "fields": {"catch_t": str(100 + n)}, "source_ref": "paged:%d" % n,
                     "published_at": published(n).strftime("%Y-%m-%dT%H:%M:%SZ")})
    end = first + len(rows)
    return {"rows": rows, "next_cursor": base64.b64encode(str(end).encode()).decode(), "complete": end >= known}

original_spec = series.spec
def spec():
    out = original_spec()
    out["data"]["datasets"][0]["rate_limit"] = "1000/s"
    return out

series.read_data = read_data
series.spec = spec
series.main()
"#;

pub(super) fn paged_open(script: &std::path::Path, now: i64) -> Session {
    let provider = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/provider-series/provider.py");
    let text = json!({"name": "my-series-provider", "version": "0.1.0", "protocol": {"min": "0.1", "max": "0.2"},
        "command": crate::python_tools::command_with_env(&[("STORY_NOW", &super::story_test::instant_text(now))],
                                                         &[script.to_str().unwrap(), provider.to_str().unwrap()])});
    let manifest = Manifest::parse(text.to_string().as_bytes(), std::path::Path::new("/"))
        .unwrap()
        .manifest;
    Session::open(
        &manifest,
        &BTreeMap::new(),
        &Options {
            stage: 1,
            ..Options::default()
        },
    )
    .map_err(|failure| failure.error)
    .unwrap()
}

/// One fetch (up to twenty answers) of the paged provider at `at`.
pub(super) fn paged_once(
    script: &std::path::Path,
    plane: &DataPlane,
    progress: &Progress,
    at: i64,
) -> (Counts, Progress, bool) {
    let session = paged_open(script, at);
    let request = json!({"id": "catch.d1"});
    let resolved = resolve(
        "story",
        &session.spec(),
        &Request::read(&request).ok().unwrap(),
    )
    .ok()
    .unwrap();
    let batch = match fetch(&session, plane, &resolved, progress, at) {
        Ok(batch) => batch,
        Err(super::Failure::Call(error)) => panic!("call: {error:?}"),
        Err(super::Failure::BadAnswer(what)) => panic!("bad answer: {what}"),
        Err(super::Failure::Refused(code)) => panic!("refused: {code}"),
        Err(super::Failure::Data(what)) => panic!("data: {what}"),
    };
    let count = |key: &str| batch.answer[key].as_u64().unwrap();
    (
        Counts {
            rows: count("rows"),
            same: count("same"),
            held: count("held"),
        },
        batch.progress.unwrap(),
        batch.answer["done"] == json!(true),
    )
}

/// The fetches of the long past at 04-12 09:00 JST (45 rows, three fetches: 20, 20 and 5);
/// `lose` are the fetches (0, 1, 2) whose progress is not kept. Then the ordinary intake of
/// 04-15 17:30 JST (3 rows more). What each row is shown from: the periods as of the minute
/// after each row's publication and the minute before.
fn long_past(lose: &[usize], restart: bool) -> LongPast {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("paged.py");
    std::fs::write(&script, PAGED).unwrap();
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut progress = Progress::default();
    let mut rows = Vec::new();
    let past = jst("04-12 09:00");
    let mut fetch_no = 0;
    loop {
        let (counts, next, done) = paged_once(&script, &plane, &progress, past);
        rows.push(counts.rows);
        let kept = !lose.contains(&fetch_no);
        if kept {
            progress = if restart {
                progress_after_a_restart(&next)
            } else {
                next
            };
        }
        fetch_no += 1;
        if (done && kept) || fetch_no > 8 {
            break;
        }
    }
    // The ordinary intake.
    let ordinary_at = jst("04-15 17:30");
    for _ in 0..3 {
        let (counts, next, done) = paged_once(&script, &plane, &progress, ordinary_at);
        rows.push(counts.rows);
        progress = if restart {
            progress_after_a_restart(&next)
        } else {
            next
        };
        if done {
            break;
        }
    }
    let view = plane.open_view().unwrap();
    let relation = relation();
    let first = day("02-26");
    let (before_intake, after_intake) = (
        shown(&view, &relation, jst("04-15 17:29")).len(),
        shown(&view, &relation, jst("04-15 17:31")).len(),
    );
    let seen = (0..50)
        .map(|n| {
            // Row n is published at 17:00 JST of its day.
            let published = jst("02-26 17:00") + n * DAY;
            let before = shown(&view, &relation, published - MINUTE).contains_key(&(first + n));
            let after = shown(&view, &relation, published + MINUTE).contains_key(&(first + n));
            (first + n, (before, after))
        })
        .collect();
    LongPast {
        rows,
        progress,
        seen,
        before_intake,
        after_intake,
    }
}

struct LongPast {
    /// The rows added by each fetch.
    rows: Vec<u64>,
    progress: Progress,
    /// For each period: shown the minute before its row was published, and the minute after.
    seen: BTreeMap<i64, (bool, bool)>,
    /// How many periods are shown the minute before and the minute after the ordinary intake.
    before_intake: usize,
    after_intake: usize,
}

/// A past of 45 rows that comes in three fetches (20, 20 and 5 rows), and then an ordinary
/// intake of 4 rows published since. Whatever stops between the fetches (a restart, or the
/// progress of one fetch not kept), the rows of the past are read from their publication
/// (that is what the past is), none of them earlier, and the rows of the ordinary intake from
/// the intake (the later of their publication and the intake: not shown before it).
#[test]
fn a_long_past_in_several_fetches_is_read_from_its_publication_whatever_stops() {
    for (lose, restart) in [
        (vec![], false),
        (vec![], true),
        (vec![0usize], true),
        (vec![1], true),
        (vec![2], true),
    ] {
        let run = long_past(&lose, restart);
        let name = format!("lose {lose:?}, restart {restart}");
        // No row is shown before its publication; the 45 of the past are shown after it, the 4
        // of the intake not yet (their publication is before the intake; they are read from
        // the intake) and the last one does not exist yet.
        assert!(run.seen.values().all(|(before, _)| !before), "{name}");
        let after: Vec<bool> = run.seen.values().map(|(_, after)| *after).collect();
        assert_eq!(after.iter().filter(|shown| **shown).count(), 45, "{name}");
        assert!(after[..45].iter().all(|shown| *shown), "{name}");
        assert_eq!((run.before_intake, run.after_intake), (45, 49), "{name}");
        // The three fetches of the past and the intake, with what the stop made it ask again.
        assert_eq!(run.rows.iter().sum::<u64>(), 49, "{name}: {:?}", run.rows);
        assert!(run.progress.caught_up, "{name}");
    }
}

// ---------------------------------------------------------------------------------------
// A past read by its period after the ordinary intakes (data.md §4.23): the rows are read from
// their publication, before the ordinary intake that took them; asked again, nothing changes.
// ---------------------------------------------------------------------------------------

/// The periods `from` to `to` (days of 2026) asked for by hand at `at`, until the provider has
/// given them: how many rows were added, and how many were the same as the stored.
fn by_hand(plane: &DataPlane, at: i64, from: &str, to: &str) -> (u64, u64) {
    let session = open(at);
    let request = json!({"id": "catch.d1",
        "period_from": format!("2026-{from}"), "period_to": format!("2026-{to}")});
    let resolved = resolve(
        "story",
        &session.spec(),
        &Request::read(&request).ok().unwrap(),
    )
    .ok()
    .unwrap();
    assert!(resolved.by_hand());
    let (mut added, mut same) = (0, 0);
    loop {
        let batch = match fetch(&session, plane, &resolved, &Progress::default(), at) {
            Ok(batch) => batch,
            Err(super::Failure::Call(error)) => panic!("call: {error:?}"),
            Err(super::Failure::BadAnswer(what)) => panic!("bad answer: {what}"),
            Err(super::Failure::Refused(code)) => panic!("refused: {code}"),
            Err(super::Failure::Data(what)) => panic!("data: {what}"),
        };
        assert!(batch.progress.is_none());
        added += batch.answer["rows"].as_u64().unwrap();
        same += batch.answer["same"].as_u64().unwrap();
        if batch.answer["done"] == json!(true) {
            return (added, same);
        }
    }
}

#[test]
fn a_past_asked_by_its_period_is_read_from_its_publication_and_asked_again_changes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut progress = Progress::default();
    for text in INTAKES {
        progress = once(&plane, &progress, jst(text)).1;
    }
    let relation = relation();
    // The days 03-04 and 03-05 are published at 17:00 and taken at 17:30 (the ordinary intake):
    // at 17:15 they are not shown.
    let at = |plane: &DataPlane| shown(&plane.open_view().unwrap(), &relation, jst("03-05 17:15"));
    let before = at(&plane);
    assert!(!before.contains_key(&day("03-05")));
    // Asked by hand at the end of the story: read from 17:00, the publication.
    let (added, _) = by_hand(&plane, jst("03-12 12:00"), "03-04", "03-06");
    assert!(added > 0);
    let once_asked = at(&plane);
    assert!(once_asked.contains_key(&day("03-05")), "{once_asked:?}");
    // The same period asked again and again: the rows, the values at every half hour and
    // what a question is told stay as after the first.
    let view = plane.open_view().unwrap();
    let (stored_once, trail_once, told_once) = (
        stored(&view, &relation),
        trail(&view, &relation),
        told(&view),
    );
    drop(view);
    for k in 1..=3 {
        let (added, same) = by_hand(
            &plane,
            jst("03-12 12:00") + k * super::story_test::HOUR,
            "03-04",
            "03-06",
        );
        assert_eq!(added, 0, "asked again ({k})");
        assert!(same > 0);
        let view = plane.open_view().unwrap();
        assert_eq!(stored(&view, &relation), stored_once, "({k})");
        assert_eq!(trail(&view, &relation), trail_once, "({k})");
        assert_eq!(told(&view), told_once, "({k})");
    }
}
