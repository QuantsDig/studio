//! Where the road from a provider's daily rows to a DigScript decision stops today (旧番号 1502).
//!
//! The chain is: the provider says a row (`data.read`) → the host takes it in (`fetch`) →
//! the Data Plane keeps it as a row of a declared relation (with the instant it is readable
//! from) → a question reads it as of a time (`series_rows`) → an expression of a Strategy
//! reads it for a day's decision. The first three links and the fourth are tested in
//! `story_test.rs` and `series_pit_table.rs`; the last one does not exist: DigScript has no
//! way to name a declared relation (before `import alt`, docs/spec/dsl.md §3).
//!
//! This is the smallest reproduction of that: one intake of the made-up catch of 旧番号 1502, the
//! stored row read through the question that works, and the lines a person would write to
//! read it in an expression: the ones that name the relation as an asset are refused by the
//! compiler, and `import alt` (added in 旧番号 1502 stage 2) is the line that reads it.

use std::collections::BTreeMap;

use qrp_data::{DataPlane, View};
use qrp_dsl::{Mode, Program, Targets};
use qrp_provider::{Manifest, Options, Session};
use serde_json::json;

use super::story_restart_test::{INTAKES, once, relation};
use super::story_test::{day, jst, open, shown};
use super::{Progress, Request, fetch, resolve};
use crate::provider_hub::progress_after_a_restart;

/// The Data Plane builders and the evaluation helper of the tests of `qrp-dsl` (`import alt`
/// is tested there with rows made by hand; here the rows come through the host).
#[path = "../../../qrp-dsl/tests/common/mod.rs"]
pub(super) mod world;

#[test]
fn the_rows_taken_in_are_read_by_a_question_but_not_by_an_expression() {
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let at = jst("03-02 17:30");
    let session = open(at);
    let resolved = resolve(
        "story",
        &session.spec(),
        &Request::read(&json!({"id": "catch.d1"})).ok().unwrap(),
    )
    .ok()
    .unwrap();
    let relation = resolved.declaration.relation();
    let mut progress = Progress::default();
    loop {
        let batch = fetch(&session, &plane, &resolved, &progress, at)
            .ok()
            .unwrap();
        progress = batch.progress.unwrap();
        if batch.answer["done"] == json!(true) {
            break;
        }
    }

    // The question a person asks reads the row that was taken in (03-02: 100 t, published
    // 03-02 17:00, taken in 17:30).
    let view = plane.open_view().unwrap();
    let seen = shown(&view, &relation, at);
    assert_eq!(seen.get(&day("03-02")), Some(&100.0));

    // An expression cannot name it, however it is spelled: the assets a Strategy may import
    // are a fixed list (`Interface::ALL`); the way to read a declared relation is its own
    // line, `import alt`, below.
    let code = |line: &str| {
        Program::compile(&format!("{line}\na.catch_t > 0"), Mode::Strategy, &[]).unwrap_err()[0]
            .code
    };
    assert_eq!(
        code(&format!("import primary {relation} as a")),
        "DSL_UNKNOWN_ASSET"
    );
    assert_eq!(code("import primary catch.d1 as a"), "DSL_UNKNOWN_ASSET");
    assert_eq!(
        code(&format!("import {relation} as a")),
        "DSL_UNKNOWN_ASSET"
    );
    // The reading line of 旧番号 1502 stage 2 (`import alt`, docs/spec/dsl.md §3) is the one that is
    // not refused: the expression compiles, and what it reads is the stored row (its values
    // are the tests of qrp-dsl `alt.rs` and qrp-strategy `alt.rs`).
    let read = Program::compile(
        &format!(
            "import primary jquants.equity.daily as s\nimport alt {relation} max_age none as a\nif(s.close > 0, a.catch_t, 0)"
        ),
        Mode::Strategy,
        &[],
    );
    assert!(read.is_ok(), "{:?}", read.err());
}

// ---------------------------------------------------------------------------------------
// The whole road (旧番号 1502): a provider's daily rows → the host's intake (a real provider process,
// `fetch`, the time of each intake) → the Data Plane → `import alt` in an expression of a
// Strategy → the value of each day's decision → the record of the run (`data_series`).
//
// `story_test.rs` / `story_restart_test.rs` check the first links through the question a person
// asks (`series_rows`), and qrp-dsl `alt.rs` checks the last ones with rows made by hand; here
// the rows of the intake are read by the expression. The expected values are worked out from
// the table of the made-up catch (what is shown at 18:00
// of each day, the row of a day being readable from the later of its publication and its
// intake, data.md 4.23), not from the code. Synthetic values only.
// ---------------------------------------------------------------------------------------

/// The made-up J-Quants prices of one instrument and a Data Plane with the intakes of `intakes`
/// taken in: the progress of the dataset kept after an intake unless its index is in `lose`
/// (rows written, the Service stopping before it writes `state.json`), and written and read back
/// the way the hub does between the intakes when `restart`.
fn taken(intakes: &[&str], lose: &[usize], restart: bool) -> (tempfile::TempDir, View) {
    let mut w = world::World::new("2026-02-26", "2026-03-12");
    let sessions = w.sessions.len();
    w.closes("72030", &vec![Some(1000.0); sessions]);
    w.classify("72030", Some("3700"));
    let (root, _) = w.open();
    let plane = DataPlane::new(root.path());
    let mut progress = Progress::default();
    for (n, at) in intakes.iter().enumerate() {
        let (_, next, _) = once(&plane, &progress, jst(at));
        if !lose.contains(&n) {
            progress = if restart {
                progress_after_a_restart(&next)
            } else {
                next
            };
        }
    }
    let view = plane.open_view().unwrap();
    (root, view)
}

fn program(max_age: &str) -> String {
    format!(
        "import primary jquants.equity.daily as c\nimport alt {} key {} max_age {max_age} as f\nif(c.close > 0, f.catch_t, 0)",
        relation(),
        super::story_test::ENTITY
    )
}

pub(super) fn decisions(view: &View, max_age: &str) -> world::Out {
    let source = program(max_age);
    let compiled = Program::compile(&source, Mode::Strategy, &[]).unwrap();
    world::run_with(
        view,
        &compiled,
        world::day("2026-02-26"),
        world::day("2026-03-12"),
        Targets::Instruments(vec!["JP_7203".to_owned()]),
    )
    .unwrap()
    .remove(0)
}

const MR: Result<f64, &str> = Err("MISSING_ROW");
const MFR: Result<f64, &str> = Err("MISSING_FRESH_ROW");

/// The decision days 02-26 Thu, 02-27 Fri, 03-02 Mon, 03-03, 03-04, 03-05, 03-06, 03-09, 03-10,
/// 03-11, 03-12. One intake each day at 17:30 JST after the first, which reaches the past on
/// 03-02 09:00: a row of the past is read from its publication (02-27's 80 from 02-27 17:00, so
/// by the decision of 02-27 although it was taken in on 03-02: data.md 4.23, "公表時刻のある過去分");
/// the row of 02-26 says no publication and is read by nobody; 03-03's level (120) is told on 03-04, the correction of 03-02 (108)
/// and 03-05's 60 then 65 on 03-05, 03-04's 95 (told late) on 03-06 and not the latest period,
/// 03-05's correction (110) on 03-10.
#[test]
fn an_expression_reads_what_the_intakes_took_in_as_the_table_says() {
    let (_root, view) = taken(&INTAKES, &[], false);
    // No limit on the age: the latest period readable at the decision, however old.
    world::assert_values(
        &decisions(&view, "none"),
        &[
            MR,
            Ok(80.0),
            Ok(100.0),
            Ok(100.0),
            Ok(120.0),
            Ok(65.0),
            Ok(65.0),
            Ok(65.0),
            Ok(110.0),
            Ok(110.0),
            Ok(110.0),
        ],
    );
    // A day of age at most (calendar days from the period to the decision day): a series that is
    // a day late or has stopped is not read as one that was kept up. The weekend counts, and
    // after the last intake the value of 03-05 ages out (the source says nothing more).
    world::assert_values(
        &decisions(&view, "1d"),
        &[
            MR,
            Ok(80.0),
            Ok(100.0),
            Ok(100.0),
            Ok(120.0),
            Ok(65.0),
            Ok(65.0),
            MFR,
            MFR,
            MFR,
            MFR,
        ],
    );
    // Only the same period: 03-05's 65 is read on 03-05, and the late 95 of 03-04 is not read by
    // anyone (it was told after a newer period was).
    world::assert_values(
        &decisions(&view, "0d"),
        &[
            MR,
            Ok(80.0),
            Ok(100.0),
            MFR,
            MFR,
            Ok(65.0),
            MFR,
            MFR,
            MFR,
            MFR,
            MFR,
        ],
    );
}

/// The Service stopped and started between every intake, and an intake whose progress was not
/// kept (rows written, the stop before `state.json`): the decisions of every day are those of the
/// run that was not stopped, for each limit on the age.
#[test]
fn a_stop_between_the_intakes_changes_no_decision() {
    let (_straight_root, straight) = taken(&INTAKES, &[], false);
    let (_restart_root, restarted) = taken(&INTAKES, &[], true);
    let mut runs = vec![("restart", restarted)];
    // The intakes of 03-02 09:00 (the past), 03-03 (nothing new), 03-05 (the page that says one
    // period twice) and 03-10 (the last), each asked again from the progress before it.
    let mut keep = Vec::new();
    for lost in [0usize, 2, 4, 9] {
        let (root, view) = taken(&INTAKES, &[lost], true);
        keep.push(root);
        runs.push(("lost", view));
    }
    for max_age in ["none", "1d", "0d"] {
        let expected = decisions(&straight, max_age);
        for (what, view) in &runs {
            assert_eq!(decisions(view, max_age), expected, "{what} {max_age}");
        }
    }
}

/// The Service was off from 03-03 to 03-09 (no intake): the row of a day is read from the later
/// of its publication and its intake (data.md 4.23), so the decisions of those days read the
/// old value; with a limit on the age they have none, and the first intake after that tells
/// everything at once.
#[test]
fn days_without_an_intake_read_the_old_value_or_none_when_the_limit_says_so() {
    let late = ["03-02 09:00", "03-02 17:30", "03-10 17:30"];
    for restart in [false, true] {
        let (_root, view) = taken(&late, &[], restart);
        world::assert_values(
            &decisions(&view, "none"),
            &[
                MR,
                Ok(80.0),
                Ok(100.0),
                Ok(100.0),
                Ok(100.0),
                Ok(100.0),
                Ok(100.0),
                Ok(100.0),
                // 03-10 17:30 tells everything through 03-10: the corrected 03-02, 03-03's 120,
                // 03-04's 95 and 03-05's 110 (the two rows of the page are the last one).
                Ok(110.0),
                Ok(110.0),
                Ok(110.0),
            ],
            // restart: {restart}
        );
        world::assert_values(
            &decisions(&view, "1d"),
            &[
                MR,
                Ok(80.0),
                Ok(100.0),
                Ok(100.0),
                MFR,
                MFR,
                MFR,
                MFR,
                MFR,
                MFR,
                MFR,
            ],
        );
    }
}

/// What the record of the run says of the series it read (`data_series`) is what the intakes
/// brought, and the days it says the limit left without a value are those of the decisions.
#[test]
fn the_record_of_a_run_says_what_the_intakes_brought_and_the_days_left_without_a_value() {
    let (_root, view) = taken(&INTAKES, &[], false);
    let stale = |max_age: &str| {
        let query = json!({"kind": "instruments", "strategy": {"definition": {"script": program(max_age)}}});
        crate::data_series::of_query(&view, &query).unwrap()[0].clone()
    };
    let none = stale("none");
    assert_eq!(none["relation"], relation());
    assert_eq!(none["read"], json!({"key": super::story_test::ENTITY}));
    assert_eq!(none["held"], true);
    // r1 to r10 of the table except the one that says again what is shown (r9): nine rows, of
    // which the held one (02-26, no publication) is one.
    assert_eq!(none["rows"], 9, "{none}");
    // The last intake that brought a row is the one of 03-10 (the correction): its receipt.
    assert_eq!(none["last_fetched_at"], "2026-03-10T08:30:00Z", "{none}");
    assert!(none.get("stale_days").is_none(), "{none}");
    // Days left without a value by the limit, as the decisions above (the sessions up to the
    // last price): 1d leaves 03-09 to 03-12 (4), 0d leaves 03-03, 03-04, 03-06, 03-09 to 03-12 (7).
    assert_eq!(stale("1d")["stale_days"], 4);
    assert_eq!(stale("0d")["stale_days"], 7);
}

/// The decision days of `world::World::new("2026-02-26", "2026-03-12")`.
const DECISION_DAYS: [&str; 11] = [
    "02-26", "02-27", "03-02", "03-03", "03-04", "03-05", "03-06", "03-09", "03-10", "03-11",
    "03-12",
];

/// Whatever intake comes later, it does not change a decision of a day before it (a row of an
/// ordinary intake is read from its intake, never before): the decisions of the run that has
/// taken in the first `k` intakes are those of the whole run for the days that were over by the
/// last of them, for every `k` and every limit on the age. (The first intake, the past, reads
/// from the publication of its rows: it settles the days before it only.)
#[test]
fn a_later_intake_changes_no_decision_of_a_day_before_it() {
    let (_whole_root, whole) = taken(&INTAKES, &[], false);
    let ages = ["none", "1d", "0d"];
    let expected: Vec<_> = ages.iter().map(|age| decisions(&whole, age)).collect();
    // Each stop is taken in once and read under every limit (the taking in is the slow part).
    for k in 1..=INTAKES.len() {
        let (_root, part) = taken(&INTAKES[..k], &[], false);
        let last = INTAKES[k - 1];
        // A day is over when the next intake cannot be read by its decision (18:00 JST):
        // the intake of the day at 17:30 can, so only the days before the 09:00 one.
        let (date, clock) = last.split_once(' ').unwrap();
        let over = |d: &str| {
            if clock == "17:30" {
                day(d) <= day(date)
            } else {
                day(d) < day(date)
            }
        };
        for (max_age, expected) in ages.iter().zip(&expected) {
            let got = decisions(&part, max_age);
            for (i, d) in DECISION_DAYS.iter().enumerate() {
                if over(d) {
                    assert_eq!(
                        (got.values[i], got.reasons[i]),
                        (expected.values[i], expected.reasons[i]),
                        "{max_age}: {d} after {k} intakes"
                    );
                }
            }
        }
    }
}

/// The series provider that fails when `FLAKY` says so: `refuse` (an error of its own), `die`
/// (the process ends in the middle of the call), `garbage` (an answer that is not one).
const FLAKY: &str = r#"
import importlib.util, os, sys
spec_ = importlib.util.spec_from_file_location("series_provider", sys.argv[1])
series = importlib.util.module_from_spec(spec_)
spec_.loader.exec_module(series)
original = series.read_data

def read_data(params):
    mode = os.environ.get("FLAKY", "")
    if mode == "refuse":
        raise series.Refusal("INTERNAL", "made-up failure")
    if mode == "die":
        os._exit(3)
    if mode == "garbage":
        return {"rows": "not a list"}
    out = original(params)
    if mode == "instrument":
        for row in out["rows"]:
            row["entity"] = "7203"
    return out

original_spec = series.spec

def spec():
    out = original_spec()
    if os.environ.get("FLAKY") == "instrument":
        out["data"]["datasets"][0]["entity"] = {"kind": "instrument", "scheme": "JP_CODE"}
    return out

series.read_data = read_data
series.spec = spec
series.main()
"#;

/// One fetch (until the provider says it has given what it has) at `at` of the provider started
/// in `mode`; the progress after it, or what failed.
fn flaky_once(
    script: &std::path::Path,
    mode: &str,
    plane: &DataPlane,
    progress: &Progress,
    at: i64,
) -> Result<Progress, String> {
    let provider = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/provider-series/provider.py");
    let text = json!({"name": "my_series_provider", "version": "0.1.0", "protocol": {"min": "0.1", "max": "0.2"},
        "command": crate::python_tools::command_with_env(
            &[("STORY_NOW", &super::story_test::instant_text(at)), ("FLAKY", mode)],
            &[script.to_str().unwrap(), provider.to_str().unwrap()])});
    let manifest = Manifest::parse(text.to_string().as_bytes(), std::path::Path::new("/"))
        .unwrap()
        .manifest;
    let session = Session::open(
        &manifest,
        &BTreeMap::new(),
        &Options {
            stage: 1,
            ..Options::default()
        },
    )
    .map_err(|failure| failure.error.to_string())?;
    let resolved = resolve(
        "story",
        &session.spec(),
        &Request::read(&json!({"id": "catch.d1"})).ok().unwrap(),
    )
    .ok()
    .unwrap();
    let mut progress = progress.clone();
    loop {
        let batch = match fetch(&session, plane, &resolved, &progress, at) {
            Ok(batch) => batch,
            Err(super::Failure::Call(error)) => return Err(format!("call: {error}")),
            Err(super::Failure::BadAnswer(what)) => return Err(format!("bad answer: {what}")),
            Err(super::Failure::Refused(code)) => return Err(format!("refused: {code}")),
            Err(super::Failure::Data(what)) => return Err(format!("data: {what}")),
        };
        progress = batch.progress.unwrap();
        if batch.answer["done"] == json!(true) {
            return Ok(progress);
        }
    }
}

/// The provider fails in the intake of 03-04 17:30 (an error of its own, its process ending in the
/// middle of the call, an answer that is not one): nothing is stored of that intake and the
/// progress stays as it was, so the next intake (03-05) asks again and tells all of it from its own
/// time. The decisions are those of the run in which the intake of 03-04 did not happen: the
/// 120 of 03-03 is read from 03-05 and not on 03-04, and nothing else differs from the whole run.
#[test]
fn an_intake_the_provider_failed_leaves_nothing_and_the_next_one_tells_it_all() {
    let (_whole_root, whole) = taken(&INTAKES, &[], false);
    let (_skipped_root, skipped) = {
        let skipped: Vec<&str> = INTAKES
            .iter()
            .copied()
            .filter(|at| *at != "03-04 17:30")
            .collect();
        taken(&skipped, &[], false)
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("flaky.py");
    std::fs::write(&script, FLAKY).unwrap();
    for mode in ["refuse", "die", "garbage"] {
        let mut w = world::World::new("2026-02-26", "2026-03-12");
        let sessions = w.sessions.len();
        w.closes("72030", &vec![Some(1000.0); sessions]);
        w.classify("72030", Some("3700"));
        let (root, _) = w.open();
        let plane = DataPlane::new(root.path());
        let mut progress = Progress::default();
        for at in INTAKES {
            let failing = at == "03-04 17:30";
            let before = (progress.clone(), rows(&plane));
            let result = flaky_once(
                &script,
                if failing { mode } else { "" },
                &plane,
                &progress,
                jst(at),
            );
            if failing {
                assert!(result.is_err(), "{mode}: {result:?}");
                // The progress is the one before, and not a row was written.
                assert_eq!((progress.clone(), rows(&plane)), before, "{mode}");
            } else {
                progress = result.unwrap_or_else(|e| panic!("{mode} {at}: {e}"));
            }
        }
        let view = plane.open_view().unwrap();
        for max_age in ["none", "1d", "0d"] {
            assert_eq!(
                decisions(&view, max_age),
                decisions(&skipped, max_age),
                "{mode} {max_age}"
            );
        }
        // And it is only the day of the failed intake that differs from the whole run.
        let (a, b) = (decisions(&view, "none"), decisions(&whole, "none"));
        let differing: Vec<&str> = DECISION_DAYS
            .iter()
            .enumerate()
            .filter(|(i, _)| (a.values[*i], a.reasons[*i]) != (b.values[*i], b.reasons[*i]))
            .map(|(_, d)| *d)
            .collect();
        assert_eq!(differing, ["03-04"], "{mode}");
        assert_eq!(
            a.values[4],
            Some(100.0),
            "{mode}: 03-04 reads the old level"
        );
    }
}

fn rows(plane: &DataPlane) -> usize {
    plane
        .open_view()
        .unwrap()
        .declared(&relation())
        .map_or(0, |d| d.rows())
}

/// The same table, taken in as the series of an instrument (the provider's key is the code
/// `7203`, the entity kind `instrument`) and read `by jp_code`: the decisions of `JP_7203` are
/// those of the series read by its key above, an instrument the series has no row for has
/// `MISSING_ROW`, and the record says how the keys were taken for instruments.
#[test]
fn a_series_of_instruments_taken_in_is_read_by_the_code_of_each_instrument() {
    let (_key_root, by_key) = taken(&INTAKES, &[], false);
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("flaky.py");
    std::fs::write(&script, FLAKY).unwrap();
    let mut w = world::World::new("2026-02-26", "2026-03-12");
    let sessions = w.sessions.len();
    w.closes("72030", &vec![Some(1000.0); sessions]);
    w.classify("72030", Some("3700"));
    w.closes("67580", &vec![Some(2000.0); sessions]);
    w.classify("67580", Some("3700"));
    let (root, _) = w.open();
    let plane = DataPlane::new(root.path());
    let mut progress = Progress::default();
    for at in INTAKES {
        progress = flaky_once(&script, "instrument", &plane, &progress, jst(at)).unwrap();
    }
    let view = plane.open_view().unwrap();
    let by_code = |max_age: &str| {
        let source = format!(
            "import primary jquants.equity.daily as c\nimport alt {} by jp_code max_age {max_age} as f\nif(c.close > 0, f.catch_t, 0)",
            relation()
        );
        let compiled = Program::compile(&source, Mode::Strategy, &[]).unwrap();
        world::run_with(
            &view,
            &compiled,
            world::day("2026-02-26"),
            world::day("2026-03-12"),
            Targets::Instruments(vec!["JP_7203".to_owned(), "JP_6758".to_owned()]),
        )
        .unwrap()
    };
    for max_age in ["none", "1d", "0d"] {
        let outs = by_code(max_age);
        let of = |target: &str| outs.iter().find(|out| out.target == target).unwrap();
        let expected = decisions(&by_key, max_age);
        assert_eq!(
            (&of("JP_7203").values, &of("JP_7203").reasons),
            (&expected.values, &expected.reasons),
            "{max_age}"
        );
        // The instrument the series says nothing of has no row, whatever the limit.
        assert!(
            of("JP_6758")
                .reasons
                .iter()
                .all(|reason| *reason == Some("MISSING_ROW")),
            "{max_age}: {:?}",
            of("JP_6758")
        );
    }
    let query = |max_age: &str| {
        let script = format!(
            "import primary jquants.equity.daily as c\nimport alt {} by jp_code max_age {max_age} as f\nif(c.close > 0, f.catch_t, 0)",
            relation()
        );
        let query = json!({"kind": "instruments", "strategy": {"definition": {"script": script}}});
        crate::data_series::of_query(&view, &query).unwrap()[0].clone()
    };
    let none = query("none");
    assert_eq!(none["read"], json!({"by": "jp_code"}));
    assert_eq!(none["rows"], 9, "{none}");
    // The one key, 7203, is of the form of a code and is the code of one instrument of the view.
    // (`entities` counts a key once for each file it has rows in, 2 here for one key: reported,
    // not matched here.)
    assert_eq!(
        (
            none["keys"]["unmappable"].clone(),
            none["keys"]["ambiguous"].clone(),
            none["keys"]["mapped"].clone()
        ),
        (json!(0), json!(0), json!(1)),
        "{none}"
    );
    // The days the limit left without a value: those of the one instrument it is read for (the
    // other has no row at all, which is not a stale day).
    assert_eq!(query("1d")["stale_days"], 4);
    assert_eq!(query("0d")["stale_days"], 7);
}
