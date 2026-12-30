//! A row of an ordinary intake that states no publication time, taken in through the host
//! (a real provider process over a real `Session`, `fetch`, the Data Plane, the question
//! `series_rows` and an `import alt` expression of a Strategy).
//!
//! `story_test.rs` and the tests beside it hold a row with no publication only in the past (the
//! first intake that reaches the end of what the source has said): it is stored and read from no
//! time. What an ordinary intake does with such a row is written in data.md 4.23 (the table of
//! `usable_from`, and "when the progress did not stay"), and is tested at its two ends only:
//! `usable_from` as a function (`provider_data.rs`) and the rule as a model against random
//! receipts (`qrp-qql/tests/series_pit.rs`). This is the road between them.
//!
//! The expected values are those of data.md 4.23, not worked out from the code:
//!
//! - an ordinary intake: the row is read from the instant it was received (no publication to
//!   take the later of), so a decision before that instant does not see it and the decision
//!   of the day it was received (18:00 JST) does;
//! - an ordinary intake that finds rows stored and no progress at all (the progress of the
//!   intake before it was not kept): a row with no publication is held as in the past, because
//!   whether that intake was the one that reached the end is not known, and reading it from the
//!   receipt could not be told from reading the past from a time this machine did not have.
//!
//! The provider is the made-up catch of `examples/provider-series` with its source replaced by
//! two rows: 02-27's level, published at 17:00 JST of its day, and 03-03's level, which the source
//! never says a publication time for (it is told from 03-03 17:00 JST on). Synthetic values only.

use std::path::Path;

use qrp_data::{DataPlane, View};

use super::Progress;
use super::chain_test::{decisions, world};
use super::story_restart_test::{paged_once, paged_open, relation};
use super::story_test::{Counts, expected, jst, shown};
use super::{Request, fetch, resolve};
use crate::provider_hub::progress_after_a_restart;

const SOURCE: &str = r#"
import base64, importlib.util, sys
from datetime import datetime, timezone
spec_ = importlib.util.spec_from_file_location("series_provider", sys.argv[1])
series = importlib.util.module_from_spec(spec_)
spec_.loader.exec_module(series)

def at(text):
    return datetime.strptime(text, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)

# (the source can say it from, the row). The second row has no `published_at`: the source does
# not say when it published it, and nothing is made up for it.
SAID = [
    (at("2026-02-27T08:00:00Z"), {"entity": series.ENTITY, "period": "2026-02-27",
        "fields": {"catch_t": "80"}, "source_ref": "u:1", "published_at": "2026-02-27T08:00:00Z"}),
    (at("2026-03-03T08:00:00Z"), {"entity": series.ENTITY, "period": "2026-03-03",
        "fields": {"catch_t": "120"}, "source_ref": "u:2"}),
]

def read_data(params):
    if params.get("dataset") != series.DATASET:
        raise series.Refusal("NOT_SUPPORTED", "no such dataset")
    first = 0
    if params.get("cursor") is not None:
        first = int(base64.b64decode(params["cursor"]).decode())
    now = series.source_now()
    known = sum(1 for when, _ in SAID if when <= now)
    rows = [row for _, row in SAID[first:known]]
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

const MR: Result<f64, &str> = Err("MISSING_ROW");

/// Two intakes: the past at 03-02 09:00 JST (it reaches the end: the row of 02-27), then the
/// ordinary one at 03-03 17:30 JST (the row of 03-03 that states no publication). The progress
/// after the first one is kept the way the hub keeps it, or lost (`keep_first` false: the Service
/// stopped before it wrote `state.json`). The Data Plane carries the made-up J-Quants prices of
/// one instrument for the decisions of 02-26 to 03-12.
fn taken(keep_first: bool) -> (tempfile::TempDir, View, [Counts; 2]) {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("unstamped.py");
    std::fs::write(&script, SOURCE).unwrap();
    let mut w = world::World::new("2026-02-26", "2026-03-12");
    let sessions = w.sessions.len();
    w.closes("72030", &vec![Some(1000.0); sessions]);
    w.classify("72030", Some("3700"));
    let (root, _) = w.open();
    let plane = DataPlane::new(root.path());
    let mut progress = Progress::default();
    let mut counts = Vec::new();
    for (n, at) in ["03-02 09:00", "03-03 17:30"].into_iter().enumerate() {
        let (done, next, _) = paged_once(Path::new(&script), &plane, &progress, jst(at));
        counts.push(done);
        if n == 1 || keep_first {
            progress = progress_after_a_restart(&next);
        }
    }
    let view = plane.open_view().unwrap();
    let [past, ordinary]: [Counts; 2] = counts.try_into().unwrap();
    (root, view, [past, ordinary])
}

#[test]
fn an_ordinary_row_with_no_publication_is_read_from_its_receipt() {
    let (_root, view, [past, ordinary]) = taken(true);
    let counts = |c: &Counts| (c.rows, c.same, c.held);
    // The past: 02-27's row, stamped (read from its publication). The ordinary intake: the one
    // row it is told, not held (it is not of the past).
    assert_eq!(counts(&past), (1, 0, 0), "{past:?}");
    assert_eq!(counts(&ordinary), (1, 0, 0), "{ordinary:?}");
    let relation = relation();
    assert_eq!(view.declared(&relation).unwrap().rows(), 2);
    let at = |text: &str| shown(&view, &relation, jst(text));
    // Read from the receipt, 17:30 JST of 03-03: not a minute before it.
    assert_eq!(at("03-03 17:29"), expected(&[("02-27", 80.0)]));
    assert_eq!(
        at("03-03 17:30"),
        expected(&[("02-27", 80.0), ("03-03", 120.0)])
    );
    assert_eq!(
        at("12-31 00:00"),
        expected(&[("02-27", 80.0), ("03-03", 120.0)])
    );
    // The decisions (18:00 JST of the day), 02-26 Thu to 03-12 Thu: 03-03's own decision reads it.
    world::assert_values(
        &decisions(&view, "none"),
        &[
            MR,
            Ok(80.0),
            Ok(80.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
        ],
    );
}

#[test]
fn an_ordinary_row_with_no_publication_is_held_when_the_progress_before_it_was_not_kept() {
    let (_root, view, [past, again]) = taken(false);
    let counts = |c: &Counts| (c.rows, c.same, c.held);
    assert_eq!(counts(&past), (1, 0, 0), "{past:?}");
    // No progress and rows stored: the source is asked from the start, so 02-27's row is said
    // again (the same, not added), and the one with no publication is stored and held.
    assert_eq!(counts(&again), (1, 1, 1), "{again:?}");
    let relation = relation();
    assert_eq!(view.declared(&relation).unwrap().rows(), 2);
    let at = |text: &str| shown(&view, &relation, jst(text));
    // Shown at no time at all.
    for text in ["03-03 17:29", "03-03 17:30", "03-31 00:00", "12-31 00:00"] {
        assert_eq!(at(text), expected(&[("02-27", 80.0)]), "{text}");
    }
    // The newest period is the held one: a decision that read it would show 120.
    world::assert_values(
        &decisions(&view, "none"),
        &[
            MR,
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
        ],
    );
}

// ---------------------------------------------------------------------------------------
// A row with no publication that the past held, said again by a provider that gives no cursor.
//
// A provider that gives no cursor (a CSV file read whole is the common one) is asked, by the next
// ordinary intake, from the last period it gave (that period again), and the first intake held the
// rows of that period that state no publication. What data.md 4.23 says of it: a row that is
// stored is not compared with a row that is held ("読まない行とは比べない"), so the row said again
// is a new row, read from the instant of the intake that received it, never before. Held rows of a
// period that is not asked for again stay held.
//
// The source of these: 02-27's level (80) stamped; 03-02's level (100) and 03-03's (120) with no
// publication. The first intake (03-02 09:00 JST, the past) is told 02-27 and 03-02; the second
// (03-03 17:30) 03-02 again and 03-03; the third (03-04 17:30) the last period again, 03-03
// with the same value, or (`REVISED`) with 130 from 03-04 17:00 JST on. Synthetic values only.
// ---------------------------------------------------------------------------------------

const NO_CURSOR: &str = r#"
import importlib.util, sys
from datetime import datetime, timezone
spec_ = importlib.util.spec_from_file_location("series_provider", sys.argv[1])
series = importlib.util.module_from_spec(spec_)
spec_.loader.exec_module(series)

def at(text):
    return datetime.strptime(text, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)

HONOUR_PERIOD = True
REVISED = False

def level(period, value, published=None):
    row = {"entity": series.ENTITY, "period": period, "fields": {"catch_t": value}}
    if published:
        row["published_at"] = published
    return row

# (the source can say it from, the row). A later row of a period is its correction: the source is a
# file that is read whole, so it says the newest row of each period it has.
SAID = [
    (at("2026-02-27T08:00:00Z"), level("2026-02-27", "80", "2026-02-27T08:00:00Z")),
    (at("2026-03-01T23:00:00Z"), level("2026-03-02", "100")),
    (at("2026-03-03T08:00:00Z"), level("2026-03-03", "120")),
]
if REVISED:
    SAID.append((at("2026-03-04T08:00:00Z"), level("2026-03-03", "130")))

def read_data(params):
    if params.get("dataset") != series.DATASET:
        raise series.Refusal("NOT_SUPPORTED", "no such dataset")
    now = series.source_now()
    newest = {}
    for when, row in SAID:
        if when <= now:
            newest[row["period"]] = row
    low, high = params.get("period_from"), params.get("period_to")
    rows = [row for period, row in sorted(newest.items())
            if not HONOUR_PERIOD or ((low is None or period >= low) and (high is None or period < high))]
    return {"rows": rows, "complete": True}

original_spec = series.spec
def spec():
    out = original_spec()
    out["data"]["datasets"][0]["rate_limit"] = "1000/s"
    return out

series.read_data = read_data
series.spec = spec
series.main()
"#;

/// The same as [`NO_CURSOR`] with a cursor (the number of rows given), as the provider guide advises.
const WITH_CURSOR: &str = r#"
import base64, importlib.util, sys
from datetime import datetime, timezone
spec_ = importlib.util.spec_from_file_location("series_provider", sys.argv[1])
series = importlib.util.module_from_spec(spec_)
spec_.loader.exec_module(series)

def at(text):
    return datetime.strptime(text, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=timezone.utc)

def level(period, value, published=None):
    row = {"entity": series.ENTITY, "period": period, "fields": {"catch_t": value}}
    if published:
        row["published_at"] = published
    return row

SAID = [
    (at("2026-02-27T08:00:00Z"), level("2026-02-27", "80", "2026-02-27T08:00:00Z")),
    (at("2026-03-01T23:00:00Z"), level("2026-03-02", "100")),
    (at("2026-03-03T08:00:00Z"), level("2026-03-03", "120")),
]

def read_data(params):
    if params.get("dataset") != series.DATASET:
        raise series.Refusal("NOT_SUPPORTED", "no such dataset")
    first = 0
    if params.get("cursor") is not None:
        first = int(base64.b64decode(params["cursor"]).decode())
    now = series.source_now()
    known = sum(1 for when, _ in SAID if when <= now)
    rows = [row for _, row in SAID[first:known]]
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

/// One fetch like `paged_once`, with a refusal given back instead of a panic.
fn try_once(
    script: &Path,
    plane: &DataPlane,
    progress: &Progress,
    at: i64,
) -> Result<(Counts, Progress), String> {
    let session = paged_open(script, at);
    let request = serde_json::json!({"id": "catch.d1"});
    let resolved = resolve(
        "story",
        &session.spec(),
        &Request::read(&request).ok().unwrap(),
    )
    .ok()
    .unwrap();
    let batch = match fetch(&session, plane, &resolved, progress, at) {
        Ok(batch) => batch,
        Err(super::Failure::Call(error)) => return Err(format!("call: {error:?}")),
        Err(super::Failure::BadAnswer(what)) => return Err(format!("bad answer: {what}")),
        Err(super::Failure::Refused(code)) => return Err(format!("refused: {code}")),
        Err(super::Failure::Data(what)) => return Err(format!("data: {what}")),
    };
    let count = |key: &str| batch.answer[key].as_u64().unwrap();
    Ok((
        Counts {
            rows: count("rows"),
            same: count("same"),
            held: count("held"),
        },
        batch.progress.unwrap(),
    ))
}

const TIMES: [&str; 3] = ["03-02 09:00", "03-03 17:30", "03-04 17:30"];

/// The first `n` intakes of [`TIMES`] of the source `text`, on one Data Plane with the made-up
/// prices for the decisions of 02-26 to 03-12: the counts of each, and the view after them.
/// `Err` is the refusal of the first intake that was refused.
fn intakes(text: &str, n: usize) -> Result<(tempfile::TempDir, View, Vec<Counts>), String> {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("no_cursor.py");
    std::fs::write(&script, text).unwrap();
    let mut w = world::World::new("2026-02-26", "2026-03-12");
    let sessions = w.sessions.len();
    w.closes("72030", &vec![Some(1000.0); sessions]);
    w.classify("72030", Some("3700"));
    let (root, _) = w.open();
    let plane = DataPlane::new(root.path());
    let mut progress = Progress::default();
    let mut counts = Vec::new();
    for at in &TIMES[..n] {
        let (done, next) = try_once(&script, &plane, &progress, jst(at))?;
        counts.push(done);
        progress = progress_after_a_restart(&next);
    }
    let view = plane.open_view().unwrap();
    drop(dir);
    Ok((root, view, counts))
}

fn no_cursor(revised: bool) -> String {
    NO_CURSOR.replace(
        "REVISED = False",
        if revised {
            "REVISED = True"
        } else {
            "REVISED = False"
        },
    )
}

fn counts(c: &Counts) -> (u64, u64, u64) {
    (c.rows, c.same, c.held)
}

#[test]
fn a_held_row_said_again_by_a_provider_with_no_cursor_is_read_from_the_receipt_that_said_it_again()
{
    let (_root, view, got) = intakes(&no_cursor(false), 3).unwrap();
    // Past: 02-27 stamped, 03-02 stored and held. The ordinary intake asks from the last period
    // (03-02) again and is told 03-02 again and 03-03: both added (the held row is not compared),
    // neither held. The third asks from 03-03 and is told the same value: not added.
    assert_eq!(counts(&got[0]), (2, 0, 1), "{got:?}");
    assert_eq!(counts(&got[1]), (2, 0, 0), "{got:?}");
    assert_eq!(counts(&got[2]), (0, 1, 0), "{got:?}");
    let relation = relation();
    // The rows: 02-27, 03-02 held, 03-02 again, 03-03. The same value said again adds none.
    assert_eq!(view.declared(&relation).unwrap().rows(), 4);
    let at = |text: &str| shown(&view, &relation, jst(text));
    // QQL `series_rows` with `as_of`. Before the first intake and between the intakes: only the
    // stamped row (the held one is read by nobody, whatever the time).
    for text in [
        "03-01 00:00",
        "03-02 08:59",
        "03-02 09:00",
        "03-02 12:00",
        "03-03 12:00",
    ] {
        assert_eq!(at(text), expected(&[("02-27", 80.0)]), "{text}");
    }
    // The receipt of the second intake, 03-03 17:30: the minute before, the instant, the minute after.
    assert_eq!(at("03-03 17:29"), expected(&[("02-27", 80.0)]));
    let from_receipt = expected(&[("02-27", 80.0), ("03-02", 100.0), ("03-03", 120.0)]);
    assert_eq!(at("03-03 17:30"), from_receipt);
    assert_eq!(at("03-03 17:31"), from_receipt);
    // The same value said again by the third intake changes nothing at any time.
    assert_eq!(at("03-04 17:29"), from_receipt);
    assert_eq!(at("03-04 17:30"), from_receipt);
    assert_eq!(at("12-31 00:00"), from_receipt);
    // `import alt`, the decisions of 18:00 JST, 02-26 Thu to 03-12 Thu: 03-02's decision does not
    // read 03-02's level (100, received on 03-03) but the latest it could read (02-27's 80); 03-03's
    // decision reads 03-03's own level.
    world::assert_values(
        &decisions(&view, "none"),
        &[
            MR,
            Ok(80.0),
            Ok(80.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
        ],
    );
}

#[test]
fn a_correction_said_by_a_later_intake_is_read_from_its_own_receipt_and_the_past_does_not_move() {
    let (_root, view, got) = intakes(&no_cursor(true), 3).unwrap();
    // The third intake is told 03-03 with 130 (corrected from 03-04 17:00 JST): added.
    assert_eq!(counts(&got[2]), (1, 0, 0), "{got:?}");
    let relation = relation();
    assert_eq!(view.declared(&relation).unwrap().rows(), 5);
    let at = |text: &str| shown(&view, &relation, jst(text));
    let first = expected(&[("02-27", 80.0), ("03-02", 100.0), ("03-03", 120.0)]);
    // The minute before the third receipt, the instant, the minute after.
    assert_eq!(at("03-04 17:29"), first);
    assert_eq!(
        at("03-04 17:30"),
        expected(&[("02-27", 80.0), ("03-02", 100.0), ("03-03", 130.0)])
    );
    assert_eq!(
        at("03-04 17:31"),
        expected(&[("02-27", 80.0), ("03-02", 100.0), ("03-03", 130.0)])
    );
    // `import alt`: 03-03's decision (18:00 of 03-03) still reads 120, 03-04's reads 130.
    world::assert_values(
        &decisions(&view, "none"),
        &[
            MR,
            Ok(80.0),
            Ok(80.0),
            Ok(120.0),
            Ok(130.0),
            Ok(130.0),
            Ok(130.0),
            Ok(130.0),
            Ok(130.0),
            Ok(130.0),
            Ok(130.0),
        ],
    );
    // Going back in time: what was shown at a time before an intake is what the view of the
    // intakes before it showed, however many intakes came after.
    for (n, times) in [
        (
            1,
            &["03-01 00:00", "03-02 09:00", "03-02 12:00", "03-03 17:29"][..],
        ),
        (
            2,
            &["03-03 17:30", "03-03 23:59", "03-04 12:00", "03-04 17:29"][..],
        ),
    ] {
        let (_r, earlier, _) = intakes(&no_cursor(true), n).unwrap();
        for text in times {
            assert_eq!(
                shown(&earlier, &relation, jst(text)),
                at(text),
                "after {n} intakes and after 3, as of {text}"
            );
        }
    }
    // The decisions of the days before an intake are the same in the view without it: after the
    // first intake alone, every decision reads 02-27's 80 (03-02's level is held); after two, the
    // days to 03-03 are as above and 03-04 on reads 120.
    let (_r, after_one, _) = intakes(&no_cursor(true), 1).unwrap();
    world::assert_values(
        &decisions(&after_one, "none"),
        &[
            MR,
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
            Ok(80.0),
        ],
    );
    let (_r, after_two, _) = intakes(&no_cursor(true), 2).unwrap();
    world::assert_values(
        &decisions(&after_two, "none"),
        &[
            MR,
            Ok(80.0),
            Ok(80.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
            Ok(120.0),
        ],
    );
}

#[test]
fn a_provider_with_a_cursor_is_not_asked_for_the_period_again_so_the_held_row_stays_held() {
    let (_root, view, got) = intakes(WITH_CURSOR, 3).unwrap();
    // Past: 02-27 stamped, 03-02 held. The next intake goes on from the cursor and is told 03-03
    // only; the third has nothing new.
    assert_eq!(counts(&got[0]), (2, 0, 1), "{got:?}");
    assert_eq!(counts(&got[1]), (1, 0, 0), "{got:?}");
    assert_eq!(counts(&got[2]), (0, 0, 0), "{got:?}");
    let relation = relation();
    let at = |text: &str| shown(&view, &relation, jst(text));
    assert_eq!(at("03-03 17:29"), expected(&[("02-27", 80.0)]));
    for text in ["03-03 17:30", "03-04 17:30", "12-31 00:00"] {
        assert_eq!(
            at(text),
            expected(&[("02-27", 80.0), ("03-03", 120.0)]),
            "{text}"
        );
    }
}

#[test]
fn a_provider_with_no_cursor_that_ignores_the_period_asked_for_is_refused_at_the_second_intake() {
    // The file is said whole each time, so 02-27 comes again, before the period asked for
    // (03-02 on): the answer is refused (data.md 4.23, the answers that are outside the period).
    let text = NO_CURSOR.replace("HONOUR_PERIOD = True", "HONOUR_PERIOD = False");
    let refused = intakes(&text, 2).map(|_| ()).unwrap_err();
    assert!(refused.contains("bad answer"), "{refused}");
}
