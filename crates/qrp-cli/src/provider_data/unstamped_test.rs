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
use super::story_restart_test::{paged_once, relation};
use super::story_test::{Counts, expected, jst, shown};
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
