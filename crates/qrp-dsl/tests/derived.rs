//! The derived store (docs/spec/data.md §4.8): an evaluation that resumes from stored
//! states gives bit for bit the values of one that computes every day, after the states are
//! built, after a day is appended and they are extended, after a day is received again
//! with other values and they are cut back, and when a stored state is corrupt or of
//! another version (then it is not used).

mod common;

use std::path::Path;

use common::*;
use qrp_data::{DataPlane, Date, View};
use qrp_dsl::derived::{Item, Options, standing, update};
use qrp_dsl::{Evaluation, Mode, Program, Request, Targets, evaluate};
use serde_json::json;

/// The daily batch's options: a fixed moment and a disk with room.
const NOW: Options = Options {
    now: 1_800_000_000,
    free_bytes: u64::MAX,
    min_free_bytes: 0,
};

const CODES: [&str; 4] = ["13010", "72030", "67580", "99840"];

/// Per target: values (as bits) and reason codes, in day order.
type Lanes = Vec<(String, Vec<Option<u64>>, Vec<Option<&'static str>>)>;

fn lanes(
    view: &View,
    program: &Program,
    from: Date,
    to: Date,
    targets: &Targets,
) -> (Lanes, Evaluation) {
    lanes_admitting(view, program, (from, to), targets, true)
}

/// [`lanes`] with the days outside the primary membership as they are computed
/// (`primary_admission` false) or not.
fn lanes_admitting(
    view: &View,
    program: &Program,
    (from, to): (Date, Date),
    targets: &Targets,
    primary_admission: bool,
) -> (Lanes, Evaluation) {
    let request = Request {
        from,
        to,
        targets: targets.clone(),
        primary_admission,
    };
    let mut out: Lanes = Vec::new();
    let evaluation = evaluate(program, view, &request, |lane| {
        let k = match out.iter().position(|(t, _, _)| t == lane.target) {
            Some(k) => k,
            None => {
                out.push((lane.target.to_owned(), Vec::new(), Vec::new()));
                out.len() - 1
            }
        };
        let (_, values, reasons) = &mut out[k];
        assert_eq!(values.len(), lane.first_day, "windows in day order");
        values.extend(
            lane.values
                .iter()
                .zip(lane.reasons)
                .map(|(v, r)| r.is_none().then_some(v.to_bits())),
        );
        reasons.extend(lane.reasons.iter().map(|r| r.map(|r| r.code())));
    })
    .unwrap();
    (out, evaluation)
}

fn bar(code: &str, date: Date, close: f64, factor: f64) -> serde_json::Value {
    json!({"Date": date.to_string(), "Code": code, "O": close, "H": close, "L": close,
           "C": close, "Vo": 1000.0, "AdjFactor": factor})
}

fn close(t: usize, i: usize) -> f64 {
    100.0 + ((t * 7 + i * 13) % 23) as f64 - (t % 5) as f64 * 0.25
}

/// Fourteen months of calendar; prices through `through` (a few days are missing and one
/// instrument splits 2:1).
fn world(through: Date) -> (tempfile::TempDir, View, Vec<Date>) {
    let mut w = World::new("2023-11-01", "2024-12-31");
    let s = w.sessions.clone();
    for (i, code) in CODES.iter().enumerate() {
        let mut product = 1.0;
        for (t, d) in s.iter().enumerate().filter(|(_, d)| **d <= through) {
            if !observed(i, t, usize::MAX) {
                continue;
            }
            let factor = if i == 1 && *d == day("2024-04-01") {
                product *= 0.5;
                0.5
            } else {
                1.0
            };
            w.bar(
                code,
                *d,
                Some(close(t, i) / product),
                Some(1000.0),
                Some(factor),
            );
            w.master_row(
                code,
                *d,
                Some(if i % 2 == 0 { "0050" } else { "3700" }),
                "011",
            );
        }
    }
    let (root, view) = w.open();
    (root, view, s)
}

/// Whether instrument `i` of [`world`] has a row on session `t` (the sessions after
/// `through`, appended by the tests, have every instrument's row).
fn observed(i: usize, t: usize, through: usize) -> bool {
    t > through || i == 2 || (t * (i + 3)) % 29 != 7
}

/// The first session from which every instrument has `n` observations before `base`.
fn back(base: usize, n: usize, through: usize) -> usize {
    (0..CODES.len())
        .map(|i| {
            (0..base)
                .rev()
                .filter(|&u| observed(i, u, through))
                .nth(n.wrapping_sub(1))
                .map_or(base, |u| if n == 0 { base } else { u })
        })
        .min()
        .unwrap()
}

fn publish(root: &Path, rows: Vec<serde_json::Value>) -> qrp_data::Publication {
    let plane = DataPlane::new(root);
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_daily_bars(json!({ "data": rows }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap()
}

/// The expressions stored and compared: every kind of stateful function, nested ones and
/// one under a cross-sectional function. Only the prefix functions and `month_start` have
/// stored states; the expressions of history functions alone are `NO_STATE`, and history
/// functions over or under stored nodes read their windows again when they resume.
fn sources(start: Date) -> Vec<String> {
    let start = format!("start=\"{start}T00:00:00+00:00\"");
    let bar = "input primary c: equity_bar\n";
    vec![
        format!("{bar}rolling_mean(100 * wilder_mean(c.close, 5, {start}), 3)"),
        format!("{bar}lag(c.close, 5) + difference(c.close, 3)"),
        format!("{bar}pct_change(c.adj_close, 2)"),
        format!("{bar}rolling_std(c.close, 10) + ema(c.close, 6, {start})"),
        format!("{bar}rci(c.close, 9)"),
        format!("{bar}cumulative_max(c.close, {start}) - c.close"),
        format!("{bar}bars_since(c.close >= 118, {start})"),
        format!("{bar}cumulative_sum(c.close, {start}) - c.close"),
        format!("{bar}value_when(c.close >= 118, c.close - lag(c.close, 1), {start})"),
        format!(
            "{bar}rolling_corr(c.close, c.volume, 6) * rolling_beta(c.close, lag(c.close, 1), 4)"
        ),
        format!("{bar}rank(rolling_mean(pct_change(c.close), 3))"),
        format!("{bar}lag(rank(c.close), 2)"),
        format!("{bar}rolling_beta(pct_change(c.close), mean(pct_change(c.close)), 5)"),
        format!("{bar}c.close / month_start(c.close)"),
        format!("{bar}lag(top_n(c.close, 2), 1)"),
        format!("{bar}lag(wilder_mean(c.close, 5, {start}), 4)"),
        format!("{bar}wilder_mean(rolling_mean(cumulative_sum(c.close, {start}), 3), 4, {start})"),
        format!(
            "{bar}rolling_mean(month_start(c.close), 4) - month_start(rolling_mean(c.close, 3))"
        ),
        format!("{bar}cumulative_max(rolling_mean(c.close, 3), {start})"),
        format!("{bar}min_since(c.close >= 118, c.close, {start}) / c.close"),
        format!(
            "{bar}max_since(c.close >= 118, c.close, {start}) - mean_since(c.close >= 118, c.close, {start})"
        ),
        // The condition is unknown (a division by zero) on the days whose close is 105.
        format!("{bar}min_since(c.close / (c.close - 105) >= 5, c.close, {start})"),
        // The 2nd and the 3rd newest event (a state of its own, of several cells).
        format!("{bar}value_when(c.close >= 118, c.close - lag(c.close, 1), {start}, nth=2)"),
        format!("{bar}value_when(c.close >= 118, c.close, {start}, nth=3) - c.close"),
    ]
}

/// The index in [`sources`] of an expression whose one stored node is its root's operand
/// (`cumulative_max(c.close) - c.close`): it resumes from the boundary after the day
/// before its first output day.
const AT_ROOT: usize = 5;

fn targets() -> Targets {
    Targets::Instruments(CODES.iter().map(|c| format!("JP_{}", &c[..4])).collect())
}

/// Whether each outcome is `expected`, or `NO_STATE` (an expression without stored nodes);
/// per outcome, whether it has stored nodes.
#[track_caller]
fn outcomes_are(outcomes: &[String], expected: &str) -> Vec<bool> {
    assert!(
        outcomes.iter().all(|o| o == expected || o == "NO_STATE"),
        "{outcomes:?}"
    );
    assert!(outcomes.iter().any(|o| o == expected), "{outcomes:?}");
    outcomes.iter().map(|o| o != "NO_STATE").collect()
}

/// Builds or extends the store for `programs` (one item each) and returns the outcomes.
fn store(view: &View, programs: &[Program]) -> Vec<String> {
    let items: Vec<Item<'_>> = programs
        .iter()
        .enumerate()
        .map(|(k, p)| Item {
            name: k.to_string(),
            programs: vec![p],
        })
        .collect();
    let report = update(view, &items, &NOW).unwrap();
    report.items.into_iter().map(|i| i.outcome).collect()
}

/// Every program over every period gives the same output with the store as without, and
/// the last day alone resumes when the program has stored nodes (`stored`).
#[track_caller]
fn assert_identical(
    root: &Path,
    programs: &[Program],
    stored: &[bool],
    periods: &[(Date, Date)],
    last: Date,
) {
    let plane = DataPlane::new(root);
    for budget in [None, Some(1), Some(2)] {
        let mut with = plane.open_view().unwrap();
        let mut without = plane.open_view().unwrap();
        without.set_derived_root(None);
        for view in [&mut with, &mut without] {
            let per_month = CODES.len() * 23 * qrp_data::WINDOW_BYTES_PER_CELL;
            view.set_window_bytes(budget.map_or(usize::MAX / 2, |m: usize| m * per_month));
        }
        for (k, program) in programs.iter().enumerate() {
            for &(from, to) in periods {
                let (a, ea) = lanes(&with, program, from, to, &targets());
                let (b, eb) = lanes(&without, program, from, to, &targets());
                assert_eq!(a, b, "program {k} {from}..{to} {budget:?}");
                assert_eq!(ea.sessions, eb.sessions);
                assert_eq!(ea.warmup_sessions, eb.warmup_sessions);
                assert_eq!(eb.resumed_after, None);
                // One instrument alone (read without the others when no lane reads
                // another) gives its lane of all of them, resuming when they do (from
                // the boundary its own lane needs).
                for lane in &a {
                    let one = Targets::Instruments(vec![lane.0.clone()]);
                    let (alone, e) = lanes(&with, program, from, to, &one);
                    assert_eq!(
                        alone,
                        std::slice::from_ref(lane),
                        "program {k} {from}..{to} {budget:?}"
                    );
                    assert_eq!(e.sessions, ea.sessions);
                    assert_eq!(e.resumed_after.is_some(), ea.resumed_after.is_some());
                }
            }
            let (_, e) = lanes(&with, program, last, last, &targets());
            assert_eq!(
                e.resumed_after.is_some(),
                stored[k],
                "program {k}: the last day"
            );
        }
    }
}

fn periods(s: &[Date], last: usize) -> Vec<(Date, Date)> {
    vec![
        (s[last], s[last]),
        (s[last - 1], s[last]),
        (s[40], s[last]),
        (day("2024-03-01"), day("2024-09-30")),
        (s[63], s[200]),
        (day("2024-07-08"), day("2024-07-19")),
    ]
}

#[test]
fn built_extended_and_cut_back_states_give_the_same_values() {
    let through = day("2024-12-20");
    let (root, view, s) = world(through);
    let last = s.iter().position(|d| *d == through).unwrap();
    let programs: Vec<Program> = sources(s[3]).iter().map(|src| compile(src)).collect();
    let stored = outcomes_are(&store(&view, &programs), "BUILT");
    // Built again over the same view: nothing to do.
    assert_eq!(outcomes_are(&store(&view, &programs), "UP_TO_DATE"), stored);
    assert_identical(root.path(), &programs, &stored, &periods(&s, last), s[last]);
    let (_, e) = lanes(&view, &programs[AT_ROOT], s[last], s[last], &targets());
    assert_eq!(e.resumed_after, Some(s[last - 1]));
    // A stored node under a history function resumes from a boundary before the window
    // the function reads (here the first session of the month).
    let (_, e) = lanes(&view, &programs[0], s[last], s[last], &targets());
    let month = s
        .iter()
        .rposition(|d| d.month() != s[last].month())
        .unwrap();
    assert_eq!(e.resumed_after, Some(s[month]));

    // A day is appended: the stored states still serve it (after the previous last day),
    // and then are extended from there.
    let next = s[last + 1];
    let rows = CODES
        .iter()
        .enumerate()
        .map(|(i, code)| {
            bar(
                code,
                next,
                close(last + 1, i) / if i == 1 { 0.5 } else { 1.0 },
                1.0,
            )
        })
        .collect();
    assert!(matches!(
        publish(root.path(), rows),
        qrp_data::Publication::Published {
            rewritten_from: None,
            ..
        }
    ));
    let view = DataPlane::new(root.path()).open_view().unwrap();
    let (_, e) = lanes(&view, &programs[AT_ROOT], next, next, &targets());
    assert_eq!(
        e.resumed_after,
        Some(s[last]),
        "resumes after the old last day"
    );
    assert_identical(
        root.path(),
        &programs,
        &stored,
        &periods(&s, last + 1),
        next,
    );
    let items: Vec<Item<'_>> = vec![Item {
        name: "all".into(),
        programs: programs.iter().collect(),
    }];
    let report = update(&view, &items, &NOW).unwrap();
    assert_eq!(report.items[0].outcome, "EXTENDED");
    // From the first day the plan's longest window reads (`rolling_std(c.close, 10)`: 9
    // observations of every instrument before the new last day `last + 1`) or, if earlier,
    // a stored node's boundary (the first session of the month under a history function).
    assert_eq!(
        report.items[0].resumed_after,
        Some(s[back(last + 1, 9, last) - 1].min(s[month]))
    );
    assert_eq!(report.items[0].valid_through, Some(next));
    assert_identical(
        root.path(),
        &programs,
        &stored,
        &periods(&s, last + 1),
        next,
    );

    // A day received again with another close: the states after it are not used from the
    // moment it is published, and the next update cuts them back and computes again.
    let again = day("2024-08-14");
    let t = s.iter().position(|d| *d == again).unwrap();
    let publication = publish(
        root.path(),
        vec![bar("13010", again, close(t, 0) + 3.0, 1.0)],
    );
    assert!(matches!(
        publication,
        qrp_data::Publication::Published { rewritten_from: Some(d), .. } if d == again
    ));
    let view = DataPlane::new(root.path()).open_view().unwrap();
    for program in &programs {
        let (_, e) = lanes(&view, program, next, next, &targets());
        assert!(
            e.resumed_after.is_none_or(|d| d < again),
            "no state after the re-received day: {:?}",
            e.resumed_after
        );
    }
    assert_identical_without_resume_check(root.path(), &programs, &periods(&s, last + 1));
    let report = update(&view, &items, &NOW).unwrap();
    assert_eq!(report.items[0].outcome, "EXTENDED");
    assert!(report.items[0].resumed_after.unwrap() < again);
    assert!(report.removed_boundaries > 0, "{report:?}");
    assert_identical(
        root.path(),
        &programs,
        &stored,
        &periods(&s, last + 1),
        next,
    );
}

#[track_caller]
fn assert_identical_without_resume_check(
    root: &Path,
    programs: &[Program],
    periods: &[(Date, Date)],
) {
    let plane = DataPlane::new(root);
    let with = plane.open_view().unwrap();
    let mut without = plane.open_view().unwrap();
    without.set_derived_root(None);
    for program in programs {
        for &(from, to) in periods {
            assert_eq!(
                lanes(&with, program, from, to, &targets()).0,
                lanes(&without, program, from, to, &targets()).0,
                "{from}..{to}"
            );
        }
    }
}

/// The state files of every Artifact of the store.
fn state_files(root: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for node in std::fs::read_dir(root.join("derived/nodes")).unwrap() {
        for file in std::fs::read_dir(node.unwrap().path()).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_some_and(|e| e == "state") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

#[test]
fn corrupt_or_other_version_states_are_not_used() {
    let through = day("2024-10-31");
    let (root, view, s) = world(through);
    let last = s.iter().position(|d| *d == through).unwrap();
    let program = compile(&sources(s[3])[AT_ROOT]);
    assert_eq!(store(&view, std::slice::from_ref(&program)), ["BUILT"]);
    let (expected, e) = lanes(&view, &program, s[last], s[last], &targets());
    assert_eq!(e.resumed_after, Some(s[last - 1]));
    let check = |what: &str| {
        let view = DataPlane::new(root.path()).open_view().unwrap();
        let (actual, e) = lanes(&view, &program, s[last], s[last], &targets());
        assert_eq!(actual, expected, "{what}");
        e.resumed_after
    };
    let files = state_files(root.path());
    assert!(
        files.len() > 2,
        "month boundaries and the last days: {files:?}"
    );
    // Each file of the last two boundaries, corrupted in turn: one changed byte.
    let newest: Vec<_> = files
        .iter()
        .filter(|f| {
            let name = f.file_name().unwrap().to_string_lossy();
            let seen: usize = name.split('.').next().unwrap().parse().unwrap();
            seen >= last
        })
        .cloned()
        .collect();
    for file in &newest {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let before_last = name.starts_with(&format!("{last}."));
        let original = std::fs::read(file).unwrap();
        let mut bytes = original.clone();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0x40;
        std::fs::write(file, &bytes).unwrap();
        let resumed = check("a corrupt state");
        if before_last {
            assert!(resumed.is_none_or(|d| d < s[last - 1]), "{resumed:?}");
        }
        std::fs::write(file, &bytes[..bytes.len() - 7]).unwrap();
        check("a truncated state");
        std::fs::write(file, &original).unwrap();
    }
    assert_eq!(check("restored"), Some(s[last - 1]));
    // A manifest of another code version or Data Plane format.
    let node = std::fs::read_dir(root.path().join("derived/nodes"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let manifest = node.join("manifest.json");
    let original = std::fs::read_to_string(&manifest).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&original).unwrap();
    value["code"] = json!("0000");
    std::fs::write(&manifest, value.to_string()).unwrap();
    assert_eq!(check("another code version"), None);
    let mut value: serde_json::Value = serde_json::from_str(&original).unwrap();
    value["data_format"] = json!(1);
    std::fs::write(&manifest, value.to_string()).unwrap();
    assert_eq!(check("another Data Plane format"), None);
    std::fs::write(&manifest, "{").unwrap();
    assert_eq!(check("an unreadable manifest"), None);
    // The next update rebuilds what it cannot use, and leaves nothing it does not.
    let view = DataPlane::new(root.path()).open_view().unwrap();
    assert_eq!(store(&view, std::slice::from_ref(&program)), ["BUILT"]);
    assert_eq!(check("rebuilt"), Some(s[last - 1]));
    let names: Vec<String> = std::fs::read_dir(&node)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names
            .iter()
            .all(|n| n == "manifest.json" || n.ends_with(".state")),
        "{names:?}"
    );
}

/// The options of an update `days` days after [`NOW`].
fn after_days(days: u64) -> Options {
    Options {
        now: NOW.now + days * 86_400,
        ..NOW
    }
}

/// Every item's nodes are live and kept whatever the store's size; a node no item reaches
/// is kept (and still serves a Preview) for 30 days after the last update that found it
/// live, and removed after them (user decision 2026-10-22).
#[test]
fn live_nodes_are_kept_and_the_others_for_thirty_days() {
    let through = day("2024-10-31");
    let (root, view, s) = world(through);
    let last = s.iter().position(|d| *d == through).unwrap();
    // One stored node each (`wilder_mean`, `cumulative_max`, `bars_since`).
    let programs: Vec<Program> = [AT_ROOT, 0, 6]
        .iter()
        .map(|&k| compile(&sources(s[3])[k]))
        .collect();
    let items: Vec<Item<'_>> = programs
        .iter()
        .enumerate()
        .map(|(k, p)| Item {
            name: k.to_string(),
            programs: vec![p],
        })
        .collect();
    let all = update(&view, &items, &after_days(0)).unwrap();
    assert!(all.size.bytes > 0 && all.size.nodes == 3, "{all:?}");
    // However long they stay live: nothing is removed, whatever the bytes (a manifest's
    // bytes change with its live mark, the states' do not).
    let later = update(&view, &items, &after_days(100)).unwrap();
    assert_eq!((later.size.nodes, later.removed_nodes), (3, 0), "{later:?}");
    // Items 1 and 2 are no longer saved: 30 days after day 100 their nodes are still kept
    // and serve the last day.
    let kept = update(&view, &items[..1], &after_days(130)).unwrap();
    assert_eq!((kept.size.nodes, kept.removed_nodes), (3, 0), "{kept:?}");
    for program in &programs {
        let (_, e) = lanes(&view, program, s[last], s[last], &targets());
        assert!(e.resumed_after.is_some());
    }
    // A second later they are removed; the live item's nodes are not.
    let removed = update(
        &view,
        &items[..1],
        &Options {
            now: after_days(130).now + 1,
            ..NOW
        },
    )
    .unwrap();
    assert_eq!(removed.removed_nodes, 2, "{removed:?}");
    assert_eq!(removed.size.nodes, all.items[0].nodes);
    let (_, e) = lanes(&view, &programs[0], s[last], s[last], &targets());
    assert_eq!(e.resumed_after, Some(s[last - 1]));
    let (_, e) = lanes(&view, &programs[2], s[last], s[last], &targets());
    assert_eq!(e.resumed_after, None);
    // A node that is live again is marked live again: built, and kept from then on.
    let back = update(&view, &items, &after_days(200)).unwrap();
    assert_eq!(back.items[2].outcome, "BUILT");
    let more = update(&view, &items[..1], &after_days(229)).unwrap();
    assert_eq!((more.size.nodes, more.removed_nodes), (3, 0), "{more:?}");
    // Files that are not the store's are left alone.
    std::fs::write(root.path().join("derived/nodes/README"), "mine").unwrap();
    let none = update(&view, &[], &after_days(1000)).unwrap();
    assert_eq!(none.size, Default::default(), "{none:?}");
    assert!(root.path().join("derived/nodes/README").exists());
    assert!(root.path().join("data-plane").is_dir());
}

/// Below the least free disk no state is computed or written (the items are `LOW_DISK`,
/// and the update does not fail); the states already stored are kept and still serve
/// the days they cover.
#[test]
fn a_low_disk_writes_no_new_states() {
    let through = day("2024-10-31");
    let (root, view, s) = world(through);
    let last = s.iter().position(|d| *d == through).unwrap();
    let programs: Vec<Program> = [AT_ROOT, 0]
        .iter()
        .map(|&k| compile(&sources(s[3])[k]))
        .collect();
    let items: Vec<Item<'_>> = programs
        .iter()
        .enumerate()
        .map(|(k, p)| Item {
            name: k.to_string(),
            programs: vec![p],
        })
        .collect();
    let low = Options {
        free_bytes: 9_999_999_999,
        min_free_bytes: 10_000_000_000,
        ..NOW
    };
    let report = update(&view, &items, &low).unwrap();
    assert!(report.low_disk);
    assert!(
        report.items.iter().all(|i| i.outcome == "LOW_DISK"),
        "{report:?}"
    );
    assert_eq!(report.size.nodes, 0);
    assert!(state_files(root.path()).is_empty());
    assert!(store(&view, &programs).iter().all(|o| o == "BUILT"));
    let files = state_files(root.path());
    // An appended day: not extended while the disk is low.
    let next = s[last + 1];
    let rows = CODES
        .iter()
        .enumerate()
        .map(|(i, code)| {
            bar(
                code,
                next,
                close(last + 1, i) / if i == 1 { 0.5 } else { 1.0 },
                1.0,
            )
        })
        .collect();
    publish(root.path(), rows);
    let view = DataPlane::new(root.path()).open_view().unwrap();
    let report = update(&view, &items, &low).unwrap();
    assert!(
        report.items.iter().all(|i| i.outcome == "LOW_DISK"),
        "{report:?}"
    );
    assert_eq!(state_files(root.path()), files);
    assert_identical_without_resume_check(root.path(), &programs, &periods(&s, last + 1));
    let (_, e) = lanes(&view, &programs[0], next, next, &targets());
    assert_eq!(e.resumed_after, Some(s[last]));
    assert!(store(&view, &programs).iter().all(|o| o == "EXTENDED"));
}

/// Every stored state by node and boundary (`seen`), read through the manifests: the bytes
/// of its file, which hold the node, the boundary, the view's instruments and the states.
fn stored_states(derived: &Path) -> std::collections::BTreeMap<(String, usize), Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    for node in std::fs::read_dir(derived.join("nodes")).unwrap() {
        let dir = node.unwrap().path();
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
        for boundary in manifest["boundaries"].as_array().unwrap() {
            let seen = boundary["seen"].as_u64().unwrap() as usize;
            let file = dir.join(boundary["file"].as_str().unwrap());
            let name = dir.file_name().unwrap().to_string_lossy().into_owned();
            out.insert((name, seen), std::fs::read(file).unwrap());
        }
    }
    out
}

/// The view of `root` with its derived store at `derived`, read in windows of `months`
/// calendar months (`None`: one window).
fn view_at(root: &Path, derived: &Path, months: Option<usize>) -> View {
    let mut view = DataPlane::new(root).open_view().unwrap();
    view.set_derived_root(Some(derived.to_owned()));
    let per_month = CODES.len() * 23 * qrp_data::WINDOW_BYTES_PER_CELL;
    view.set_window_bytes(months.map_or(usize::MAX / 2, |m| m * per_month));
    view
}

/// The daily batch evaluates every item as one plan: the states it stores are bit for bit
/// those that each item stores alone (instrument, market and group lanes, shared nodes).
#[test]
fn one_plan_for_every_item_stores_what_each_item_stores_alone() {
    let through = day("2024-12-20");
    let (root, _, s) = world(through);
    let programs: Vec<Program> = sources(s[3])
        .into_iter()
        .chain(lane_sources(s[3]).into_iter().map(|(src, ..)| src))
        .map(|src| compile(&src))
        .collect();
    let items: Vec<Item<'_>> = programs
        .iter()
        .enumerate()
        .map(|(k, p)| Item {
            name: k.to_string(),
            programs: vec![p],
        })
        .collect();
    let dirs = tempfile::tempdir().unwrap();
    let (alone, together) = (dirs.path().join("alone"), dirs.path().join("together"));
    let mut outcomes = Vec::new();
    for item in &items {
        let view = view_at(root.path(), &alone, None);
        let report = update(&view, std::slice::from_ref(item), &NOW).unwrap();
        // An item whose stored nodes an earlier item stored has nothing to do.
        outcomes.push(report.items[0].outcome.replace("UP_TO_DATE", "BUILT"));
    }
    let stored = outcomes_are(&outcomes, "BUILT");
    let view = view_at(root.path(), &together, None);
    let report = update(&view, &items, &NOW).unwrap();
    let outcomes: Vec<String> = report.items.iter().map(|i| i.outcome.clone()).collect();
    assert_eq!(outcomes_are(&outcomes, "BUILT"), stored);
    let (a, b) = (stored_states(&alone), stored_states(&together));
    assert!(a.len() > programs.len());
    assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
    for (key, bytes) in &a {
        assert!(*bytes == b[key], "{key:?}: the states differ");
    }
    // What the store holds says so too, without evaluating: no item is behind.
    let standing = standing(&view, &items).unwrap();
    assert_eq!(standing.last, Some(through));
    assert_eq!(standing.with_states, stored.iter().filter(|s| **s).count());
    assert_eq!(standing.behind, Vec::<String>::new());
    // Against a store that holds nothing, every item with states is behind.
    let empty = view_at(root.path(), &dirs.path().join("empty"), None);
    let behind = qrp_dsl::derived::standing(&empty, &items).unwrap().behind;
    assert_eq!(behind.len(), standing.with_states);
    // The second update of the whole set has nothing to do.
    let report = update(&view, &items, &NOW).unwrap();
    let outcomes: Vec<String> = report.items.iter().map(|i| i.outcome.clone()).collect();
    assert_eq!(outcomes_are(&outcomes, "UP_TO_DATE"), stored);
}

/// Items whose populations differ (the primary import's restriction) are each brought up
/// to date: an evaluation has one population, so the batch evaluates one plan per
/// population, and stores what each item stores alone.
#[test]
fn items_of_different_populations_are_each_stored() {
    let through = day("2024-12-20");
    let (root, _, s) = world(through);
    let start = format!("start=\"{}T00:00:00+00:00\"", s[3]);
    let body = format!("rank(rolling_mean(wilder_mean(c.close, 5, {start}), 3))");
    let programs: Vec<Program> = ["", " sectors 0050", " sectors 3700", " sectors 0050"]
        .iter()
        .map(|restriction| {
            let source = format!("input primary c: equity_bar{restriction}\n{body}");
            Program::compile_shared(&source, Mode::Feature, &[]).unwrap()
        })
        .collect();
    let items: Vec<Item<'_>> = programs
        .iter()
        .enumerate()
        .map(|(k, p)| Item {
            name: k.to_string(),
            programs: vec![p],
        })
        .collect();
    let dirs = tempfile::tempdir().unwrap();
    let (alone, together) = (dirs.path().join("alone"), dirs.path().join("together"));
    for item in &items {
        let view = view_at(root.path(), &alone, None);
        let report = update(&view, std::slice::from_ref(item), &NOW).unwrap();
        assert!(matches!(&*report.items[0].outcome, "BUILT" | "UP_TO_DATE"));
    }
    let view = view_at(root.path(), &together, None);
    let report = update(&view, &items, &NOW).unwrap();
    let outcomes: Vec<&str> = report.items.iter().map(|i| &*i.outcome).collect();
    assert_eq!(outcomes, ["BUILT"; 4]);
    let (a, b) = (stored_states(&alone), stored_states(&together));
    assert!(!a.is_empty());
    assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
    for (key, bytes) in &a {
        assert!(*bytes == b[key], "{key:?}: the states differ");
    }
    // An item whose own expressions differ is refused alone, and the others are stored.
    let mixed = Item {
        name: "mixed".into(),
        programs: vec![&programs[1], &programs[2]],
    };
    let view = view_at(root.path(), &dirs.path().join("mixed"), None);
    let plain = Item {
        name: "plain".into(),
        programs: vec![&programs[0]],
    };
    let report = update(&view, &[mixed, plain], &NOW).unwrap();
    let outcomes: Vec<&str> = report.items.iter().map(|i| &*i.outcome).collect();
    assert_eq!(outcomes, ["DSL_RESTRICTION_MIXED", "BUILT"]);
}

/// The stored states are the same whatever the evaluation's windows (one window, or one or
/// two months each), and whether they were extended from the day before (day N's states
/// are day N − 1's with one day's update) or built from the calendar's first session.
#[test]
fn states_do_not_depend_on_windows_or_on_resuming() {
    let through = day("2024-12-19");
    let (root, _, s) = world(through);
    let last = s.iter().position(|d| *d == through).unwrap();
    let programs: Vec<Program> = sources(s[3])
        .into_iter()
        .chain(lane_sources(s[3]).into_iter().map(|(src, ..)| src))
        .map(|src| compile(&src))
        .collect();
    let items: Vec<Item<'_>> = vec![Item {
        name: "all".into(),
        programs: programs.iter().collect(),
    }];
    let dirs = tempfile::tempdir().unwrap();
    let dir = |name: &str| dirs.path().join(name);
    // Day N − 1's states, then day N appended.
    let report = update(&view_at(root.path(), &dir("daily"), Some(1)), &items, &NOW).unwrap();
    assert_eq!(report.items[0].outcome, "BUILT");
    let next = s[last + 1];
    let rows = CODES
        .iter()
        .enumerate()
        .map(|(i, code)| {
            bar(
                code,
                next,
                close(last + 1, i) / if i == 1 { 0.5 } else { 1.0 },
                1.0,
            )
        })
        .collect();
    publish(root.path(), rows);
    let report = update(&view_at(root.path(), &dir("daily"), Some(1)), &items, &NOW).unwrap();
    assert_eq!(report.items[0].outcome, "EXTENDED");
    assert!(report.items[0].resumed_after.unwrap() < s[last]);
    let daily = stored_states(&dir("daily"));
    assert!(daily.keys().any(|(_, seen)| *seen == last + 2));
    for (name, months) in [("one", None), ("monthly", Some(1)), ("two", Some(2))] {
        let view = view_at(root.path(), &dir(name), months);
        let report = update(&view, &items, &NOW).unwrap();
        assert_eq!(report.items[0].outcome, "BUILT", "{name}");
        let built = stored_states(&dir(name));
        assert_eq!(
            built.keys().collect::<Vec<_>>(),
            daily.keys().collect::<Vec<_>>(),
            "{name}"
        );
        for (key, bytes) in &built {
            assert!(*bytes == daily[key], "{name} {key:?}: the states differ");
        }
    }
}

/// How the last day of an expression resumes from the store: the evaluation starts on
/// the day of the stored nodes' boundary, less the cells their inputs' history functions
/// read.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Resumes {
    /// It has no stored node (`NO_STATE`).
    Never,
    /// From the boundary after the day before it (every stored node is an operand of the
    /// root), less `n` observations of every instrument (past its missing days).
    DayBefore(usize),
    /// From the boundary of the month's first session (a history function reads a stored
    /// node's values), less `n` observations of every instrument.
    Month(usize),
}

/// Expressions with history and prefix functions on the market lane and on group lanes
/// (and instrument expressions over them), with the targets they are output for and how
/// their last day resumes.
fn lane_sources(start: Date) -> Vec<(String, Targets, Resumes)> {
    let start = format!("start=\"{start}T00:00:00+00:00\"");
    let bar = "input primary c: equity_bar\n";
    let head = "input primary c: equity_bar\ninput s: sector33\n";
    let groups = || Targets::Groups(vec!["0050".into(), "3700".into()]);
    use Resumes::{DayBefore, Month, Never};
    vec![
        (
            format!("{bar}lag(mean(pct_change(c.close)), 1)"),
            Targets::Market,
            Never,
        ),
        (
            format!("{bar}cumulative_sum(mean(pct_change(c.close)), {start})"),
            Targets::Market,
            DayBefore(1),
        ),
        (
            format!("{bar}c.close - lag(mean(c.close), 2)"),
            targets(),
            Never,
        ),
        (
            format!("{head}rolling_mean(group_mean(c.close, s), 3)"),
            groups(),
            Never,
        ),
        (
            format!("{head}c.close - lag(group_mean(c.close, s), 1)"),
            targets(),
            Never,
        ),
        (
            format!("{head}rolling_mean(c.close - group_mean(c.close, s), 4)"),
            targets(),
            Never,
        ),
        (
            format!(
                "{head}cumulative_sum(group_mean(pct_change(c.close), s) - mean(pct_change(c.close)), {start})"
            ),
            groups(),
            DayBefore(1),
        ),
        (
            format!("{bar}lag(cumulative_sum(mean(pct_change(c.close)), {start}), 3)"),
            Targets::Market,
            Month(1),
        ),
        (
            format!("{head}rolling_mean(cumulative_sum(group_mean(c.close, s), {start}), 3)"),
            groups(),
            Month(0),
        ),
        (
            format!("{head}c.close - lag(cumulative_sum(group_mean(c.close, s), {start}), 2)"),
            targets(),
            Month(0),
        ),
        (
            format!("{bar}month_start(mean(c.close))"),
            Targets::Market,
            DayBefore(0),
        ),
    ]
}

/// Whether the day after which the last day `s[t]` resumed is as `resumes` says (`month`:
/// the calendar index of the last session of the month before it) in [`world`] with
/// prices through `s[through]`.
#[track_caller]
fn assert_resumed(
    resumed: &[Option<Date>],
    resumes: &[Resumes],
    s: &[Date],
    t: usize,
    through: usize,
) {
    let month = s[..t]
        .iter()
        .rposition(|d| d.month() != s[t].month())
        .unwrap();
    let back = |base: usize, n: usize| back(base, n, through);
    for (k, (r, how)) in resumed.iter().zip(resumes).enumerate() {
        let expected = match *how {
            Resumes::Never => None,
            Resumes::DayBefore(n) => Some(s[back(t, n) - 1]),
            Resumes::Month(n) => Some(s[back(month + 1, n) - 1]),
        };
        assert_eq!(*r, expected, "program {k}");
    }
}

/// Every program over every period gives the same output with the store as without
/// (window budgets of 1 and 2 months and one window); returns, per program, the day after
/// which the last day alone resumed.
#[track_caller]
fn assert_lanes_identical(
    root: &Path,
    cases: &[(Program, Targets)],
    periods: &[(Date, Date)],
    last: Date,
) -> Vec<Option<Date>> {
    let plane = DataPlane::new(root);
    let mut resumed = Vec::new();
    for budget in [None, Some(1), Some(2)] {
        let mut with = plane.open_view().unwrap();
        let mut without = plane.open_view().unwrap();
        without.set_derived_root(None);
        for view in [&mut with, &mut without] {
            let per_month = CODES.len() * 23 * qrp_data::WINDOW_BYTES_PER_CELL;
            view.set_window_bytes(budget.map_or(usize::MAX / 2, |m: usize| m * per_month));
        }
        resumed.clear();
        for (k, (program, targets)) in cases.iter().enumerate() {
            for &(from, to) in periods {
                let (a, ea) = lanes(&with, program, from, to, targets);
                let (b, eb) = lanes(&without, program, from, to, targets);
                assert!(!a.is_empty());
                assert_eq!(a, b, "program {k} {from}..{to} {budget:?}");
                assert_eq!(ea.sessions, eb.sessions);
                assert_eq!(ea.warmup_sessions, eb.warmup_sessions);
                assert_eq!(eb.resumed_after, None);
            }
            resumed.push(lanes(&with, program, last, last, targets).1.resumed_after);
        }
    }
    resumed
}

fn store_cases(view: &View, cases: &[(Program, Targets)]) -> Vec<String> {
    let programs: Vec<Program> = cases.iter().map(|(p, _)| p.clone()).collect();
    store(view, &programs)
}

/// Market and group lane states (one market series; one state per group key) are stored
/// and resumed with the same rules as the instruments' states: built, extended after an
/// appended day, cut back after a re-received day; and a group key that appears after the
/// states were stored makes them unused until they are built again with it.
#[test]
fn market_and_group_states_resume_as_a_full_recompute() {
    let through = day("2024-12-20");
    let (root, view, s) = world(through);
    let last = s.iter().position(|d| *d == through).unwrap();
    let sources = lane_sources(s[3]);
    let resumes: Vec<Resumes> = sources.iter().map(|(.., r)| *r).collect();
    let cases: Vec<(Program, Targets)> = sources
        .into_iter()
        .map(|(src, targets, _)| (compile(&src), targets))
        .collect();
    let stored: Vec<bool> = resumes.iter().map(|r| *r != Resumes::Never).collect();
    assert_eq!(outcomes_are(&store_cases(&view, &cases), "BUILT"), stored);
    assert_eq!(
        outcomes_are(&store_cases(&view, &cases), "UP_TO_DATE"),
        stored
    );
    let resumed = assert_lanes_identical(root.path(), &cases, &periods(&s, last), s[last]);
    assert_resumed(&resumed, &resumes, &s, last, last);

    // An appended day: served from the states after the old last day, then extended.
    let next = s[last + 1];
    let rows = CODES
        .iter()
        .enumerate()
        .map(|(i, code)| {
            bar(
                code,
                next,
                close(last + 1, i) / if i == 1 { 0.5 } else { 1.0 },
                1.0,
            )
        })
        .collect();
    publish(root.path(), rows);
    let view = DataPlane::new(root.path()).open_view().unwrap();
    let resumed = assert_lanes_identical(root.path(), &cases, &periods(&s, last + 1), next);
    assert_resumed(&resumed, &resumes, &s, last + 1, last);
    assert_eq!(
        outcomes_are(&store_cases(&view, &cases), "EXTENDED"),
        stored
    );
    let resumed = assert_lanes_identical(root.path(), &cases, &periods(&s, last + 1), next);
    assert_resumed(&resumed, &resumes, &s, last + 1, last);

    // A day received again with another close: no state after it is used, and the next
    // update cuts the states back to before it.
    let again = day("2024-08-14");
    let t = s.iter().position(|d| *d == again).unwrap();
    publish(
        root.path(),
        vec![bar("72030", again, close(t, 1) / 0.5 + 3.0, 1.0)],
    );
    let view = DataPlane::new(root.path()).open_view().unwrap();
    let resumed = assert_lanes_identical(root.path(), &cases, &periods(&s, last + 1), next);
    assert!(
        resumed.iter().all(|r| r.is_none_or(|d| d < again)),
        "{resumed:?}"
    );
    let items: Vec<Item<'_>> = cases
        .iter()
        .enumerate()
        .map(|(k, (p, _))| Item {
            name: k.to_string(),
            programs: vec![p],
        })
        .collect();
    let report = update(&view, &items, &NOW).unwrap();
    for (item, stored) in report.items.iter().zip(&stored) {
        if !stored {
            assert_eq!(item.outcome, "NO_STATE");
            continue;
        }
        assert_eq!(item.outcome, "EXTENDED");
        assert!(item.resumed_after.unwrap() < again, "{item:?}");
    }
    assert!(report.removed_boundaries > 0);
    let resumed = assert_lanes_identical(root.path(), &cases, &periods(&s, last + 1), next);
    assert_resumed(&resumed, &resumes, &s, last + 1, last);

    // A new group key from the next day on: the stored states lack it, so they are not
    // used where the period has the key; the update builds them again with it.
    let after = s[last + 2];
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    let rows: Vec<serde_json::Value> = CODES
        .iter()
        .enumerate()
        .map(|(i, code)| {
            bar(
                code,
                after,
                close(last + 2, i) / if i == 1 { 0.5 } else { 1.0 },
                1.0,
            )
        })
        .collect();
    ingest
        .add_daily_bars(json!({ "data": rows }).to_string().as_bytes())
        .unwrap();
    let master = json!({"data": [{"Date": after.to_string(), "Code": "13010", "CoName": "x",
        "S33": "9999", "S33Nm": "9999", "Mkt": "0111", "ProdCat": "011"}]});
    ingest.add_master(master.to_string().as_bytes()).unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    // The programs with a stored node on group lanes.
    let on_groups = |k: usize| matches!(k, 6 | 8 | 9);
    let resumed = assert_lanes_identical(root.path(), &cases, &periods(&s, last + 2), after);
    let lacking: Vec<Resumes> = (0..cases.len())
        .map(|k| match on_groups(k) {
            true => Resumes::Never,
            false => resumes[k],
        })
        .collect();
    assert_resumed(&resumed, &lacking, &s, last + 2, last);
    let outcomes = store_cases(&view, &cases);
    for (k, outcome) in outcomes.iter().enumerate() {
        let expected = match (stored[k], on_groups(k)) {
            (false, _) => "NO_STATE",
            (true, true) => "BUILT",
            (true, false) => "EXTENDED",
        };
        assert_eq!(outcome, expected, "program {k}");
    }
    let resumed = assert_lanes_identical(root.path(), &cases, &periods(&s, last + 2), after);
    assert_resumed(&resumed, &resumes, &s, last + 2, last);
}

/// The store keeps the states of the prefix functions and `month_start` only, never a
/// history function's cells (user 2026-10-22); an
/// evaluation that resumes reads the history functions' windows again from the Data Plane,
/// and a Preview in the middle of the history gives bit for bit the values computed from
/// the first day it needs.
#[test]
fn the_store_holds_no_history_and_long_windows_resume_as_from_scratch() {
    let through = day("2024-12-20");
    let (root, view, s) = world(through);
    let last = s.iter().position(|d| *d == through).unwrap();
    let start = format!("start=\"{}T00:00:00+00:00\"", s[3]);
    let bar = "input primary c: equity_bar\n";
    let program = compile(&format!(
        "{bar}rolling_mean(c.close, 120) + ema(c.close, 60, {start}) \
         + c.close * rci(lag(wilder_mean(c.close, 14, {start}), 5), 9) \
         + rolling_mean(cumulative_sum(c.close, {start}), 120)"
    ));
    assert_eq!(store(&view, std::slice::from_ref(&program)), ["BUILT"]);
    // Three Artifacts: `ema`, `wilder_mean` and `cumulative_sum`; no history function's.
    let mut kinds: Vec<String> = Vec::new();
    for node in std::fs::read_dir(root.path().join("derived/nodes")).unwrap() {
        let dir = node.unwrap().path();
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
        let op = manifest["node"].as_str().unwrap();
        kinds.push(op.split('(').next().unwrap().to_owned());
    }
    kinds.sort();
    assert_eq!(kinds, ["CumSum", "Ema", "Wilder"]);
    for file in state_files(root.path()) {
        let bytes = std::fs::read(&file).unwrap();
        assert_eq!(&bytes[..8], b"QRPSTAT4", "{file:?}");
        // Per lane a few numbers: the header and digests, then per instrument its id, a tag
        // and at most three numbers.
        assert!(bytes.len() < 400, "{file:?}: {} bytes", bytes.len());
    }
    let plane = DataPlane::new(root.path());
    let mut without = plane.open_view().unwrap();
    without.set_derived_root(None);
    let mut resumed = false;
    for budget in [None, Some(1), Some(2)] {
        let mut with = plane.open_view().unwrap();
        let per_month = CODES.len() * 23 * qrp_data::WINDOW_BYTES_PER_CELL;
        with.set_window_bytes(budget.map_or(usize::MAX / 2, |m: usize| m * per_month));
        for (from, to) in [
            (s[250], s[250]),
            (s[250], s[262]),
            (s[last], s[last]),
            (s[245], s[last]),
        ] {
            let (a, ea) = lanes(&with, &program, from, to, &targets());
            let (b, eb) = lanes(&without, &program, from, to, &targets());
            assert_eq!(a, b, "{from}..{to} {budget:?}");
            assert_eq!(ea.sessions, eb.sessions);
            assert_eq!(ea.warmup_sessions, eb.warmup_sessions);
            assert_eq!(eb.resumed_after, None);
            // Without the store from the prefix functions' `start`; with it from the first
            // day the longest window reads (`rolling_mean(_, 120)`: 119 observations of
            // every instrument) or its stored operand's boundary before it (none yet for
            // the earliest periods).
            let from = s.iter().position(|d| *d == from).unwrap();
            assert!(
                ea.resumed_after
                    .is_none_or(|d| d < s[back(from, 119, usize::MAX)]),
                "{from}: {:?}",
                ea.resumed_after
            );
            resumed |= ea.resumed_after.is_some();
            assert!(a.iter().any(|(_, v, _)| v.iter().any(Option::is_some)));
        }
    }
    assert!(resumed);
}

#[test]
fn a_window_over_a_prefix_function_from_the_calendar_head_resumes_without_a_boundary() {
    let through = day("2024-12-20");
    let (root, view, s) = world(through);
    let start = format!("start=\"{}T00:00:00+00:00\"", s[1]);
    let program = compile(&format!(
        "input primary c: equity_bar\n\
         lag(rolling_min(wilder_mean(c.close, 14, {start}), 20), 1)"
    ));
    assert_eq!(store(&view, std::slice::from_ref(&program)), ["BUILT"]);
    let plane = DataPlane::new(root.path());
    let mut without = plane.open_view().unwrap();
    without.set_derived_root(None);
    // Every period start the grid accepts, from the first: the first ones need the prefix
    // function from the calendar's head, before any boundary of the store.
    let accepted = |from: Date| {
        let request = Request {
            from,
            to: from,
            targets: targets(),
            primary_admission: true,
        };
        evaluate(&program, &without, &request, |_| {}).is_ok()
    };
    let mut compared = 0;
    for from in 1..40 {
        if !accepted(s[from]) {
            continue;
        }
        let (a, _) = lanes(&view, &program, s[from], s[from + 5], &targets());
        let (b, _) = lanes(&without, &program, s[from], s[from + 5], &targets());
        assert_eq!(a, b, "{}", s[from]);
        compared += 1;
    }
    assert!(compared > 10);
}

#[test]
fn start_first_resumes_and_stored_states_stop_when_earlier_data_arrives() {
    let mut w = World::new("2023-11-01", "2024-12-31");
    let s = w.sessions.clone();
    let begin = 60;
    for (i, code) in CODES.iter().enumerate() {
        for (t, d) in s.iter().enumerate().take(200).skip(begin) {
            w.bar(code, *d, Some(close(t, i)), Some(1000.0), Some(1.0));
            w.master_row(code, *d, Some("0050"), "011");
        }
    }
    let (root, view) = w.open();
    let program = Program::compile(
        "input primary c: equity_bar
wilder_mean(difference(c.close, 1), 5, start=first)",
        Mode::Feature,
        &[],
    )
    .unwrap();
    let programs = [program];
    outcomes_are(&store(&view, &programs), "BUILT");
    let last = s[199];
    let (late, resumed) = lanes(&view, &programs[0], last, last, &targets());
    assert!(resumed.resumed_after.is_some());
    let mut direct = DataPlane::new(root.path()).open_view().unwrap();
    direct.set_derived_root(None);
    assert_eq!(late, lanes(&direct, &programs[0], last, last, &targets()).0);

    // Earlier days move the calendar's first day: the states from the old one are not used.
    let rows: Vec<_> = CODES
        .iter()
        .enumerate()
        .flat_map(|(i, code)| (0..begin).map(move |t| (i, code, t)))
        .map(|(i, code, t)| bar(code, s[t], close(t, i) * 3.0, 1.0))
        .collect();
    publish(root.path(), rows);
    let view = DataPlane::new(root.path()).open_view().unwrap();
    let (longer, used) = lanes(&view, &programs[0], last, last, &targets());
    assert_eq!(used.resumed_after, None);
    let mut direct = DataPlane::new(root.path()).open_view().unwrap();
    direct.set_derived_root(None);
    assert_eq!(
        longer,
        lanes(&direct, &programs[0], last, last, &targets()).0
    );
    assert_ne!(longer, late);
}

/// [`CODES`] with every row, and three instruments without rows on some days: one delisted
/// after session 30, one listed on session 150, one without rows on sessions 100..180.
fn world_with_delisted() -> (tempfile::TempDir, View, Vec<Date>, Vec<&'static str>) {
    let mut w = World::new("2023-11-01", "2024-12-31");
    let s = w.sessions.clone();
    let codes: Vec<&str> = CODES
        .into_iter()
        .chain(["11110", "22220", "33330"])
        .collect();
    for (i, code) in codes.iter().enumerate() {
        for (t, d) in s.iter().enumerate() {
            let rows = match *code {
                "11110" => t <= 30,
                "22220" => t >= 150,
                "33330" => !(100..180).contains(&t),
                _ => true,
            };
            if rows {
                w.bar(
                    code,
                    *d,
                    Some(close(t, i)),
                    Some(1000.0 + (t % 7) as f64),
                    Some(1.0),
                );
                w.master_row(code, *d, Some("0050"), "011");
            }
        }
    }
    let (root, view) = w.open();
    (root, view, s, codes)
}

#[test]
fn an_instrument_without_rows_in_the_period_does_not_move_the_start_back() {
    let (_root, view, s, codes) = world_with_delisted();
    let everyone = Targets::Instruments(codes.iter().map(|c| format!("JP_{}", &c[..4])).collect());
    let feature = |source: &str| {
        Program::compile(
            &format!("input primary c: equity_bar\n{source}"),
            Mode::Feature,
            &[],
        )
        .unwrap()
    };
    // History functions whose input is missing data on a day without a row (the function
    // skips the day), each over or beside a stored prefix function.
    let skipping = [
        "rank(rolling_mean(wilder_mean(difference(c.close, 1), 5, start=first), 20))",
        "rank(pct_change(c.close, 20)) * bars_since(c.close > lag(c.close, 1), start=first)",
        "rank(rolling_std(c.close / lag(c.close, 1) - 1, 20)) \
         * cumulative_max(c.high / c.low, start=first)",
        "rank(rolling_corr(c.close, c.volume, 20)) * ema(-abs(c.close), 5, start=first)",
    ];
    // Inputs that are known on a day without a row: the window still reads its rows before.
    let reading = [
        "rank(rolling_mean(if(is_known(c.close), 1, 0), 20)) \
         * bars_since(c.close > 0, start=first)",
        "rolling_sum(if(is_known(c.close), c.close, 0), 20)",
        "rolling_sum(if(is_known(c.close) & (c.close > 0), 1, 0), 20)",
        "rank(rolling_mean(if(is_known(c.close) | (c.close > 0), 1, 0), 20))",
        "rolling_mean(c.close / 0, 5) + rolling_mean(c.close, 25)",
        "rolling_mean(c.close / 0, 5)",
        // Known on the Mondays without a row: such a window reads the rows before them.
        "rolling_sum(if(weekday() == 1, 0, c.close), 5)",
        "rolling_mean(sqrt(c.close / c.open - 2), 5)",
    ];
    let last = s.len() - 1;
    // With the days outside the primary membership as `OUTSIDE_PRIMARY_MEMBERSHIP`, and
    // as they are computed (the delisted instrument's values after its last row).
    let cases = skipping.iter().chain(&reading).enumerate();
    for ((k, source), admission) in cases.flat_map(|c| [(c, true), (c, false)]) {
        let program = feature(source);
        let programs = std::slice::from_ref(&program);
        if k < skipping.len() && admission {
            outcomes_are(&store(&view, programs), "BUILT");
        }
        // The whole calendar from the first day the expression accepts, in one evaluation.
        let first = (0..s.len())
            .find(|&f| {
                let request = Request {
                    from: s[f],
                    to: s[f],
                    targets: everyone.clone(),
                    primary_admission: admission,
                };
                evaluate(&program, &view, &request, |_| {}).is_ok()
            })
            .unwrap();
        let (whole, _) =
            lanes_admitting(&view, &program, (s[first], s[last]), &everyone, admission);
        // (The division by 0 and the root of a negative number are reasons on every day
        // with a row.)
        let known = whole.iter().all(|(_, v, _)| v.iter().any(Option::is_some));
        assert!(
            known || source.contains("/ 0") || source.contains("sqrt"),
            "{source}"
        );
        for from in [60, 99, 100, 131, 150, 181, 200, 260, last] {
            let to = (from + 12).min(last);
            let (part, evaluation) =
                lanes_admitting(&view, &program, (s[from], s[to]), &everyone, admission);
            let expected: Lanes = whole
                .iter()
                .map(|(t, v, r)| {
                    (
                        t.clone(),
                        v[from - first..=to - first].to_vec(),
                        r[from - first..=to - first].to_vec(),
                    )
                })
                .collect();
            assert_eq!(part, expected, "{source} from session {from} ({admission})");
            // The delisted instrument's rows are no longer read: the evaluation resumes
            // from a stored state instead of the calendar's first day.
            if k < skipping.len() && from >= 131 {
                assert!(evaluation.resumed_after.is_some(), "{source} from {from}");
            }
        }
        // The delisted instrument alone (no other instrument's days are evaluated), from
        // days just after its last row: a window of known cells still reads its rows.
        if source.contains("rank") {
            continue;
        }
        let alone = Targets::Instruments(vec!["JP_1111".to_owned()]);
        let of = |lanes: &Lanes, days: std::ops::RangeInclusive<usize>| -> Lanes {
            lanes
                .iter()
                .filter(|(t, _, _)| t == "JP_1111")
                .map(|(t, v, r)| {
                    (
                        t.clone(),
                        v[days.clone()].to_vec(),
                        r[days.clone()].to_vec(),
                    )
                })
                .collect()
        };
        for from in [31, 33, 40, 49, 51, 70] {
            let (part, _) =
                lanes_admitting(&view, &program, (s[from], s[from + 3]), &alone, admission);
            let expected = of(&whole, from - first..=from + 3 - first);
            assert_eq!(
                part, expected,
                "{source} alone from session {from} ({admission})"
            );
        }
    }
}

#[test]
fn one_instrument_read_from_the_calendar_head_does_not_keep_the_others_from_resuming() {
    // Eighty instruments with every row, and one whose rows stop from session 26 to 199:
    // its windows just after reach back to its rows at the calendar's head.
    let mut w = World::new("2023-11-01", "2024-12-31");
    let s = w.sessions.clone();
    let codes: Vec<String> = (0..81).map(|i| format!("{}0", 3000 + i)).collect();
    for (i, code) in codes.iter().enumerate() {
        for (t, d) in s.iter().enumerate() {
            if i == 40 && (26..200).contains(&t) {
                continue;
            }
            w.bar(
                code,
                *d,
                Some(close(t, i)),
                Some(1000.0 + (t % 7) as f64),
                Some(1.0),
            );
            w.master_row(code, *d, Some("0050"), "011");
        }
    }
    let (_root, view) = w.open();
    let everyone = Targets::Instruments(codes.iter().map(|c| format!("JP_{}", &c[..4])).collect());
    let sources = [
        "rank(rolling_mean(c.close, 30)) * bars_since(c.close > lag(c.close, 1), start=first)",
        "rank(pct_change(c.close, 20)) * rolling_std(c.close / lag(c.close, 1) - 1, 40) \
         * cumulative_max(c.high / c.low, start=first)",
        "rank(rolling_mean(c.close / mean(c.close), 30)) \
         * bars_since(c.close > lag(c.close, 1), start=first)",
    ];
    let last = s.len() - 1;
    for (source, admission) in sources.iter().flat_map(|c| [(c, true), (c, false)]) {
        let program = Program::compile(
            &format!("input primary c: equity_bar\n{source}"),
            Mode::Feature,
            &[],
        )
        .unwrap();
        if admission {
            // (The last expression's stored function is the first one's.)
            let outcomes = store(&view, std::slice::from_ref(&program));
            assert!(outcomes.iter().all(|o| o == "BUILT" || o == "UP_TO_DATE"));
        }
        let accepted = |f: &usize| {
            let request = Request {
                from: s[*f],
                to: s[*f],
                targets: everyone.clone(),
                primary_admission: admission,
            };
            evaluate(&program, &view, &request, |_| {}).is_ok()
        };
        let first = (0..s.len()).find(accepted).unwrap();
        let (whole, _) =
            lanes_admitting(&view, &program, (s[first], s[last]), &everyone, admission);
        for from in [201, 205, 215, 232, 260, last] {
            let to = (from + 12).min(last);
            let (part, evaluation) =
                lanes_admitting(&view, &program, (s[from], s[to]), &everyone, admission);
            let expected: Lanes = whole
                .iter()
                .map(|(t, v, r)| {
                    (
                        t.clone(),
                        v[from - first..=to - first].to_vec(),
                        r[from - first..=to - first].to_vec(),
                    )
                })
                .collect();
            assert_eq!(part, expected, "{source} from session {from} ({admission})");
            // The evaluation takes the stored states although one instrument is read from
            // the calendar's first days.
            // (A window of a value every lane shares, the last expression's, makes every
            // lane read from there.)
            assert!(
                evaluation.resumed_after.is_some() || source.contains("mean(c.close)"),
                "{source} from {from}"
            );
        }
    }
}
