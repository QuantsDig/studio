//! The CSV hands-on ("my_daily", a person's own daily numbers read through the host) and what a
//! comparison of two sets of numbers may and may not say. Made-up numbers only; nothing here
//! reaches a network, an account or a real file of a person.
//!
//! The provider is `tests/csv_compare/provider.py`, a copy of the sample the hands-on hands out
//! (a read-only provider of one dataset `signal.d1`, rows `code,date,published_at,value`). Every
//! scenario starts from a fresh copy of it (a template that was never used: no `state.json`, no
//! stored rows, the progress `Progress::default()`), so a comparison never needs the settings or
//! the intake history of another one to be cleared.
//!
//! What is checked (the expected values are worked out below from the table of data.md §4.23 and
//! from the rows written in each scenario, not copied from a run):
//!
//! 1. `the_same_numbers_trade_four_then_one_then_two`: one intake of the six rows of the
//!    hands-on, four instruments that all pass the price condition, then the condition that
//!    reads the numbers at 10 and at 5: 4 → 1 → 2 instruments trade. A row published after the
//!    day's 18:00 (JST) is not read for that day, and an instrument with no row is not read as 0.
//! 2. `late_rows_and_corrections_change_what_is_shown_from_the_intake_not_what_was_decided`: an
//!    ordinary intake after the first one brings a row that was published late, a correction of
//!    the last period and a new period. Each is shown from the instant it was taken in (not from
//!    its publication), the old value stays shown before that, and the decisions of the past day
//!    are the same before and after. A correction of an earlier period is not read by an ordinary
//!    intake (the provider is asked from the last period it gave); a read of that period by hand
//!    adds it, from its publication.
//! 3. `another_series_does_not_change_the_first_one`: a second copy under another name with other
//!    values, taken in into the same Data Plane, leaves every answer about the first relation
//!    (values, counts of rows, decisions) as it was; the second reads its own values.
//! 4. `a_comparison_that_took_in_no_row_is_not_a_comparison`: the same name with changed past
//!    values and an ordinary intake adds 0 rows (the values shown do not change); the check that
//!    stands in front of a comparison says it is not established. A by-hand read of the period
//!    adds rows, and then shows another value for the same past instant: so a comparison is
//!    made under another name (3), not by reading again.

use std::collections::BTreeMap;
use std::path::Path;

use qrp_data::{DataPlane, View};
use qrp_provider::{Manifest, Options, Session};
use serde_json::{Value, json};

use super::story_test::{instant_text, jst};
use super::{Progress, Request, fetch, resolve};
use crate::python_tools;

/// The Data Plane builders of the tests of `qrp-strategy` (the made-up J-Quants prices).
#[path = "../../../qrp-strategy/tests/common/mod.rs"]
mod csv_world;

pub(super) const DATASET: &str = "signal.d1";
pub(super) const CODES: [&str; 4] = ["1301", "1302", "1303", "1304"];
const HEADER: &str = "code,date,published_at,value\n";

/// The six rows of the hands-on, as written there.
pub(super) const HANDS_ON: &str = "1301,2026-03-02,2026-03-02T16:30:00+09:00,12
1302,2026-03-02,2026-03-02T17:00:00+09:00,6
1303,2026-03-02,2026-03-02T18:30:00+09:00,14
1301,2026-03-02,2026-03-03T09:00:00+09:00,8
1302,2026-03-03,2026-03-03T16:00:00+09:00,7
1301,2026-03-04,2026-03-04T16:00:00+09:00,11
";

/// A copy of the sample provider in a folder of its own, never run before.
pub(super) struct Template {
    pub(super) dir: tempfile::TempDir,
    name: String,
}

impl Template {
    pub(super) fn new(name: &str, rows: &str) -> Template {
        Template::from_source(name, rows, "provider.py")
    }

    /// The same, from another copy of the sample (the measurement copy pages its answers).
    pub(super) fn from_source(name: &str, rows: &str, file: &str) -> Template {
        let dir = tempfile::tempdir().unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/csv_compare")
            .join(file);
        let text = std::fs::read_to_string(source).unwrap();
        // The name of the series is the name the provider tells (the second copy of the
        // hands-on is made by changing this one line).
        let first = "PROVIDER = dict(name=\"my_daily\"";
        assert!(
            text.contains(first),
            "the sample no longer names itself my_daily"
        );
        let text = text.replace(first, &format!("PROVIDER = dict(name=\"{name}\""));
        std::fs::write(dir.path().join("provider.py"), text).unwrap();
        let template = Template {
            dir,
            name: name.to_owned(),
        };
        template.rows(rows);
        assert!(!template.dir.path().join("state.json").exists());
        template
    }

    /// The rows the file holds from now on (the next intake reads these).
    pub(super) fn rows(&self, rows: &str) {
        std::fs::write(self.dir.path().join("data.csv"), format!("{HEADER}{rows}")).unwrap();
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn relation(&self) -> String {
        format!("{}.{DATASET}.v1", self.name)
    }

    pub(super) fn session(&self) -> Session {
        let provider = self.dir.path().join("provider.py");
        let text = json!({"name": self.name, "version": "0.1.0", "protocol": {"min": "0.1", "max": "0.2"},
            "command": python_tools::command(&[provider.to_str().unwrap()])});
        let manifest = Manifest::parse(text.to_string().as_bytes(), Path::new("/"))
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
}

/// What one intake did, in the counts the host reports.
#[derive(Debug, PartialEq, Eq)]
struct Took {
    rows: u64,
    same: u64,
    ordinary: bool,
}

/// One intake at `at` (the provider is asked until it has given what it has). `by_hand` is a
/// period asked for by hand (`--period-from` and `--period-to`): it does not move the progress.
fn intake(
    template: &Template,
    plane: &DataPlane,
    progress: &mut Progress,
    at: &str,
    by_hand: Option<(&str, &str)>,
) -> Took {
    let session = template.session();
    let body = match by_hand {
        None => json!({"id": DATASET}),
        Some((from, to)) => json!({"id": DATASET, "period_from": from, "period_to": to}),
    };
    let resolved = resolve(
        &template.name,
        &session.spec(),
        &Request::read(&body).ok().unwrap(),
    )
    .ok()
    .unwrap();
    let mut took = Took {
        rows: 0,
        same: 0,
        ordinary: false,
    };
    loop {
        let batch = fetch(&session, plane, &resolved, progress, jst(at))
            .ok()
            .unwrap();
        took.rows += batch.answer["rows"].as_u64().unwrap();
        took.same += batch.answer["same"].as_u64().unwrap();
        took.ordinary = batch.answer["ordinary"] == json!(true);
        if let Some(next) = batch.progress {
            *progress = next;
        }
        if batch.answer["done"] == json!(true) {
            return took;
        }
    }
}

/// The check in front of a comparison: a comparison of two sets of numbers is made only if the
/// intake that was to bring the second set took in at least one row. With 0 rows the answers of
/// the two "sets" are the same set read twice, and equal answers prove nothing.
fn comparison_established(took: &Took) -> Result<(), String> {
    if took.rows == 0 {
        return Err(format!(
            "比較が成り立っていない: 取り込んだ行が0(読み直しで同じ行 {} 件を確かめただけ)。名前を替えて最初から取り込んでください",
            took.same
        ));
    }
    Ok(())
}

/// The prices the strategies read: every instrument closes at 9, and at 11 on the `spike`th
/// session (0 is 02-26 Thu, 2 is 03-02 Mon, 4 is 03-04 Wed), so the entry condition on the price
/// holds for all four instruments on that day only.
pub(super) fn plane_with_prices(spike: usize) -> (tempfile::TempDir, DataPlane) {
    let mut world = csv_world::World::new("2026-02-26", "2026-03-06");
    for code in CODES {
        let name = format!("{code}0");
        for k in 0..world.sessions.len() {
            let price = if k == spike { 11.0 } else { 9.0 };
            world.bar(&name, k, price, price);
        }
        world.classify_in(&name, "0111");
    }
    let (root, _) = world.open();
    let plane = DataPlane::new(root.path());
    (root, plane)
}

/// What the question a person asks (`series_rows`) shows for `code` as of `at` (JST): the
/// value of each period that could be read by then, by period.
pub(super) fn shown(plane: &DataPlane, relation: &str, code: &str, at: &str) -> Vec<(String, f64)> {
    let view = plane.open_view().unwrap();
    let query = json!({"kind": "series_rows", "relation": relation, "entity": code,
        "as_of": instant_text(jst(at)), "limit": 100});
    let answer = qrp_qql::series::run(&view, &qrp_qql::series::compile(&query).unwrap()).unwrap();
    let mut rows: Vec<(String, f64)> = answer["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["period"].as_str().unwrap().to_owned(),
                row["values"]["x"].as_f64().unwrap(),
            )
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows
}

pub(super) fn at(rows: &[(&str, f64)]) -> Vec<(String, f64)> {
    rows.iter().map(|(p, v)| ((*p).to_owned(), *v)).collect()
}

/// How many trades each of the four instruments made over the period, for the entry condition
/// "the price is above 10 and the number of `relation` is at least `threshold`" (no number
/// condition when `read` is `None`). The number is read the way the hands-on says: `import alt`
/// by the 4-character code, no older than the day of the decision (`max_age 0d`).
pub(super) fn trades(plane: &DataPlane, read: Option<(&str, u32)>) -> [usize; 4] {
    use qrp_qql::instruments::{compile, trace};
    use qrp_qql::portfolio::Resolved;
    use qrp_strategy::script::{lift, lower};
    let entry = match read {
        None => "if(s.close > 10, 1, 0)".to_owned(),
        Some((_, threshold)) => format!("if(s.close > 10, if(f.x >= {threshold}, 1, 0), 0)"),
    };
    let mut definition = csv_world::definition(&entry, "s.close < 10", 0.5);
    if let Some((relation, _)) = read {
        definition.declarations = format!(
            "{}\nimport alt {relation} by jp_code max_age 0d as f",
            csv_world::IMPORT
        );
    }
    let script = lift(&definition);
    let resolver = |_: &Value| -> Result<Resolved, qrp_qql::QqlError> {
        Ok(Resolved {
            source: json!({"script": script}),
            definition: lower(&script).unwrap().definition(),
        })
    };
    let query = json!({"kind": "instruments", "strategy": {"id": "csv-compare", "version": 1},
        "period": {"from": "2026-02-26", "to": "2026-03-06"}, "commission_rate": 0.0,
        "slippage_bps": 0.0, "top": 100});
    let plan = compile(&query, &resolver).unwrap();
    let mut view: View = plane.open_view().unwrap();
    CODES.map(|code| {
        trace(&mut view, &plan, &format!("JP_{code}")).unwrap()["trades"]
            .as_array()
            .unwrap()
            .len()
    })
}

fn traded(counts: [usize; 4]) -> usize {
    counts.iter().filter(|n| **n > 0).count()
}

#[test]
fn the_same_numbers_trade_four_then_one_then_two() {
    let (_root, plane) = plane_with_prices(2);
    let sample = Template::new("my_daily", HANDS_ON);
    let relation = sample.relation();
    assert_eq!(relation, "my_daily.signal.d1.v1");
    let mut progress = Progress::default();
    let took = intake(&sample, &plane, &mut progress, "03-06 19:00", None);
    // The first intake reaches the end: it is the past, every row is read from its publication.
    assert_eq!(
        took,
        Took {
            rows: 6,
            same: 0,
            ordinary: false
        }
    );
    comparison_established(&took).unwrap();

    // What each instant shows (published_at in JST: 1301 03-02 16:30 → 12, its correction
    // 03-03 09:00 → 8, 1302 17:00 → 6, 1303 18:30 → 14, 1304 nothing).
    let day2 = "03-02 18:00";
    assert_eq!(
        shown(&plane, &relation, "1301", day2),
        at(&[("2026-03-02", 12.0)])
    );
    assert_eq!(
        shown(&plane, &relation, "1302", day2),
        at(&[("2026-03-02", 6.0)])
    );
    // Published at 18:30, after the day's 18:00: not shown at 18:00, shown at 19:00. No row of
    // the day is not a 0: nothing is shown for 1304 at any instant.
    assert_eq!(shown(&plane, &relation, "1303", day2), at(&[]));
    assert_eq!(
        shown(&plane, &relation, "1303", "03-02 19:00"),
        at(&[("2026-03-02", 14.0)])
    );
    assert_eq!(shown(&plane, &relation, "1304", "03-06 19:00"), at(&[]));
    // The correction (8) is shown from its publication, and the 12 is not shown any more then.
    assert_eq!(
        shown(&plane, &relation, "1301", "03-03 10:00"),
        at(&[("2026-03-02", 8.0)])
    );

    // The price condition alone: all four instruments trade. With the number (at 18:00 of the
    // day of the decision): at least 10 → 1301 (12) only; at least 5 → 1301 (12) and 1302 (6).
    // 1303 (14) was told after 18:00 and 1304 has no row: neither is read as a number.
    let all = trades(&plane, None);
    let ten = trades(&plane, Some((&relation, 10)));
    let five = trades(&plane, Some((&relation, 5)));
    assert_eq!(all, [1, 1, 1, 1]);
    assert_eq!(ten, [1, 0, 0, 0]);
    assert_eq!(five, [1, 1, 0, 0]);
    assert_eq!([traded(all), traded(ten), traded(five)], [4, 1, 2]);
}

#[test]
fn late_rows_and_corrections_change_what_is_shown_from_the_intake_not_what_was_decided() {
    // The decision day is 03-04 (the price is above 10 on that day only).
    let (_root, plane) = plane_with_prices(4);
    let first = "1301,2026-03-04,2026-03-04T16:00:00+09:00,11
1302,2026-03-04,2026-03-04T17:00:00+09:00,6
1303,2026-03-03,2026-03-03T16:00:00+09:00,7
";
    let sample = Template::new("my_daily", first);
    let relation = sample.relation();
    let mut progress = Progress::default();
    let took = intake(&sample, &plane, &mut progress, "03-04 19:00", None);
    assert_eq!(took.rows, 3);
    comparison_established(&took).unwrap();
    let decided = |plane: &DataPlane| {
        [12, 10, 5].map(|threshold| trades(plane, Some((&relation, threshold))))
    };
    let before = decided(&plane);
    // 1301 (11) passes 10 and 5, 1302 (6) passes 5 only, nobody reads 12.
    assert_eq!(before, [[0, 0, 0, 0], [1, 0, 0, 0], [1, 1, 0, 0]]);

    // Two days later the file has, besides the three rows: 1304 for 03-04 published 03-05 10:00
    // (late), a correction of 1301's 03-04 (11 → 15, published 03-05 09:00), a new period of
    // 1302 (03-05, 8, published 03-05 16:00), and a correction of 1303's 03-03 (7 → 9), an
    // earlier period than the last one the provider gave.
    sample.rows(&format!(
        "{first}1304,2026-03-04,2026-03-05T10:00:00+09:00,30
1301,2026-03-04,2026-03-05T09:00:00+09:00,15
1302,2026-03-05,2026-03-05T16:00:00+09:00,8
1303,2026-03-03,2026-03-05T09:30:00+09:00,9
"
    ));
    let took = intake(&sample, &plane, &mut progress, "03-06 19:00", None);
    // The provider is asked from 03-04 (the last period it gave): 1301 and 1302 of 03-04 are
    // the same as stored (2 same), and the late row, the correction and the new period are
    // added (3 rows). The correction of 03-03 is not asked.
    assert_eq!(
        took,
        Took {
            rows: 3,
            same: 2,
            ordinary: true
        }
    );
    comparison_established(&took).unwrap();

    // Each is shown from the instant it was taken in (03-06 19:00), not from its publication:
    // before that the old value (or nothing) is shown.
    let (published, taken) = ("03-05 18:00", "03-06 20:00");
    assert_eq!(
        shown(&plane, &relation, "1301", published),
        at(&[("2026-03-04", 11.0)])
    );
    assert_eq!(
        shown(&plane, &relation, "1301", taken),
        at(&[("2026-03-04", 15.0)])
    );
    assert_eq!(shown(&plane, &relation, "1304", published), at(&[]));
    assert_eq!(
        shown(&plane, &relation, "1304", taken),
        at(&[("2026-03-04", 30.0)])
    );
    assert_eq!(
        shown(&plane, &relation, "1302", published),
        at(&[("2026-03-04", 6.0)])
    );
    assert_eq!(
        shown(&plane, &relation, "1302", taken),
        at(&[("2026-03-04", 6.0), ("2026-03-05", 8.0)])
    );
    // The earlier period's correction was not read: still 7.
    assert_eq!(
        shown(&plane, &relation, "1303", taken),
        at(&[("2026-03-03", 7.0)])
    );
    // What was decided on 03-04 is the same as before the intake: no reading of 15 or 30.
    assert_eq!(decided(&plane), before);

    // A read of that period by hand adds the correction, and from its publication (03-05
    // 09:30), the way the past is read: shown at 03-05 18:00 although it was taken in on 03-06.
    let took = intake(
        &sample,
        &plane,
        &mut progress,
        "03-06 19:30",
        Some(("2026-03-03", "2026-03-04")),
    );
    assert_eq!(took.rows, 1);
    assert!(!took.ordinary);
    comparison_established(&took).unwrap();
    assert_eq!(
        shown(&plane, &relation, "1303", "03-04 18:00"),
        at(&[("2026-03-03", 7.0)])
    );
    assert_eq!(
        shown(&plane, &relation, "1303", published),
        at(&[("2026-03-03", 9.0)])
    );
    assert_eq!(decided(&plane), before);
}

#[derive(Debug, PartialEq)]
struct About {
    values: Vec<Vec<(String, f64)>>,
    rows: usize,
    decisions: [[usize; 4]; 2],
}

/// Everything the first relation says: the values shown at several instants, the number of its
/// rows and the decisions, as one value to be compared with itself later.
fn about(plane: &DataPlane, relation: &str) -> About {
    let mut values = Vec::new();
    for code in CODES {
        for instant in ["03-02 18:00", "03-02 19:00", "03-03 10:00", "03-06 20:00"] {
            values.push(shown(plane, relation, code, instant));
        }
    }
    let rows = plane
        .open_view()
        .unwrap()
        .declared(relation)
        .map(|series| series.rows())
        .unwrap();
    About {
        values,
        rows,
        decisions: [10, 5].map(|threshold| trades(plane, Some((relation, threshold)))),
    }
}

#[test]
fn another_series_does_not_change_the_first_one() {
    let (_root, plane) = plane_with_prices(2);
    let first = Template::new("my_daily", HANDS_ON);
    let mut progress = Progress::default();
    comparison_established(&intake(&first, &plane, &mut progress, "03-06 19:00", None)).unwrap();
    let relation = first.relation();
    let before = about(&plane, &relation);
    // Not an empty snapshot (the comparison below would say nothing then).
    assert_eq!(before.rows, 6);
    assert_eq!(before.decisions, [[1, 0, 0, 0], [1, 1, 0, 0]]);
    assert!(before.values.iter().any(|rows| !rows.is_empty()));

    // The second copy: never used, its own name, other numbers for the same four codes (all
    // published on the day before 18:00; 1301 is low, the others high).
    let second = Template::new(
        "my_daily_b",
        "1301,2026-03-02,2026-03-02T16:00:00+09:00,3
1302,2026-03-02,2026-03-02T16:00:00+09:00,20
1303,2026-03-02,2026-03-02T16:00:00+09:00,20
1304,2026-03-02,2026-03-02T16:00:00+09:00,20
",
    );
    let relation_b = second.relation();
    assert_eq!(relation_b, "my_daily_b.signal.d1.v1");
    // Never used: nothing stored under its name, no progress.
    assert!(plane.open_view().unwrap().declared(&relation_b).is_none());
    let mut progress_b = Progress::default();
    let took = intake(&second, &plane, &mut progress_b, "03-06 19:30", None);
    assert_eq!(took.rows, 4);
    comparison_established(&took).unwrap();

    // The first one answers as before (the progress of the first is untouched too).
    assert_eq!(about(&plane, &relation), before);
    assert!(progress.period_through.is_some());
    // The second reads its own numbers: 1301 is below 10 and 5, the others are above.
    assert_eq!(
        shown(&plane, &relation_b, "1301", "03-02 18:00"),
        at(&[("2026-03-02", 3.0)])
    );
    assert_eq!(trades(&plane, Some((&relation_b, 10))), [0, 1, 1, 1]);
    assert_eq!(trades(&plane, Some((&relation_b, 5))), [0, 1, 1, 1]);
    // And the first one was not the second: a strategy that reads the first still has [1,0,0,0].
    assert_eq!(trades(&plane, Some((&relation, 10))), [1, 0, 0, 0]);
}

#[test]
fn a_comparison_that_took_in_no_row_is_not_a_comparison() {
    let (_root, plane) = plane_with_prices(2);
    let sample = Template::new("my_daily", HANDS_ON);
    let relation = sample.relation();
    let mut progress = Progress::default();
    comparison_established(&intake(&sample, &plane, &mut progress, "03-06 19:00", None)).unwrap();
    let before = about(&plane, &relation);

    // The same name, the past numbers changed in the file (1301 of 03-02: 12 → 20, 8 → 30).
    sample.rows(
        "1301,2026-03-02,2026-03-02T16:30:00+09:00,20
1302,2026-03-02,2026-03-02T17:00:00+09:00,6
1303,2026-03-02,2026-03-02T18:30:00+09:00,14
1301,2026-03-02,2026-03-03T09:00:00+09:00,30
1302,2026-03-03,2026-03-03T16:00:00+09:00,7
1301,2026-03-04,2026-03-04T16:00:00+09:00,11
",
    );
    let took = intake(&sample, &plane, &mut progress, "03-07 19:00", None);
    // The provider is asked from 03-04 only: one row, the same as stored. Nothing is added.
    assert_eq!(
        took,
        Took {
            rows: 0,
            same: 1,
            ordinary: true
        }
    );
    let message = comparison_established(&took).unwrap_err();
    assert!(message.contains("比較が成り立っていない"), "{message}");
    // And the answers are the old ones: a comparison would have compared the numbers with
    // themselves.
    assert_eq!(about(&plane, &relation), before);

    // Reading the period by hand adds rows (so it passes the check), and then the same past
    // instant shows another number: this is why a comparison is made under another name.
    let took = intake(
        &sample,
        &plane,
        &mut progress,
        "03-07 19:30",
        Some(("2026-03-02", "2026-03-03")),
    );
    assert_eq!(took.rows, 2);
    comparison_established(&took).unwrap();
    assert_eq!(
        shown(&plane, &relation, "1301", "03-02 18:00"),
        at(&[("2026-03-02", 20.0)])
    );
    assert_ne!(about(&plane, &relation), before);
}
