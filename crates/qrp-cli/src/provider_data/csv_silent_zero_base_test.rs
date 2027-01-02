//! The baseline for "the intake says 0 rows added and the numbers did not change" (the CSV
//! hands-on): what the host says in each case today, what is really different between the file and
//! what a question shows, and what an intake costs. Made-up numbers only; no network, account or
//! real file. Nothing here changes the product: this file only counts what it does now.
//!
//! Two parts:
//!
//! 1. `the_cases_today`: a table of cases. Each starts from a never-used copy of the sample
//!    provider, takes the hands-on rows in once (03-06 19:00), changes the file the way a person
//!    does, takes in again (03-07 19:00, or by hand where the case says so), and writes down
//!    (a) what the host said (calls, rows received from the provider, rows added, rows left out as
//!    the same, rows with no publication), and (b) what is true: how many (code, period) cells show
//!    a value other than the file's latest published row at the end (`stale`), how many cells show
//!    a value the file no longer has (`extra`), and whether what a question showed for an instant
//!    before the second intake changed (`past_changed`). The truth does not use the host's counts.
//!    The expected values were worked out from the rows of each case before the run.
//! 2. `measure_current` (ignored; set `CSV_CODES`, `CSV_DAYS` and, for the handed-out sample, `CSV_SAMPLE=1`;
//!    run with `-- --ignored --nocapture`):
//!    the first intake, an ordinary intake that brings nothing new, and an ordinary intake that
//!    brings one new day, of a generated file, with the time, the peak memory of the host and of the
//!    provider, the rows the provider parsed and gave, and the bytes the Data Plane grew by.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use qrp_data::DataPlane;
use serde_json::{Value, json};

use super::csv_compare_test::{
    CODES, DATASET, HANDS_ON, Template, at, plane_with_prices, shown, trades,
};
use super::story_test::jst;
use super::{Progress, Request, fetch, resolve};

/// What the host said of one intake, summed over its batches.
#[derive(Debug, Default, PartialEq, Eq, Clone)]
struct Counts {
    calls: u64,
    received: u64,
    rows: u64,
    same: u64,
    unstamped: u64,
    held: u64,
    ordinary: bool,
}

/// One intake at `at` (`MM-DD HH:MM`, JST, 2026): the provider is asked until it has given what it
/// has. `by_hand` is a period asked by hand. Returns the counts and every answer the host gave.
fn intake(
    template: &Template,
    plane: &DataPlane,
    progress: &mut Progress,
    at: &str,
    by_hand: Option<(&str, &str)>,
) -> (Counts, Vec<Value>) {
    let body = match by_hand {
        None => json!({"id": DATASET}),
        Some((from, to)) => json!({"id": DATASET, "period_from": from, "period_to": to}),
    };
    run(template, plane, progress, at, &body)
}

/// A check: what the provider says now over the whole of what it has, compared with what is shown.
/// Nothing is stored and `progress` stays as it was.
fn check_read(
    template: &Template,
    plane: &DataPlane,
    progress: &Progress,
    at: &str,
) -> (Counts, Vec<Value>) {
    let mut kept = progress.clone();
    let body = json!({"id": DATASET, "check": true});
    let answers = run(template, plane, &mut kept, at, &body);
    assert_eq!(&kept, progress, "a check does not move the progress");
    answers
}

/// A check of one span only (`--check --period-from --period-to`): reads that span, stores nothing.
fn check_read_span(
    template: &Template,
    plane: &DataPlane,
    progress: &Progress,
    at: &str,
    from: &str,
    to: &str,
) -> (Counts, Vec<Value>) {
    let mut kept = progress.clone();
    let body = json!({"id": DATASET, "check": true, "period_from": from, "period_to": to});
    let answers = run(template, plane, &mut kept, at, &body);
    assert_eq!(&kept, progress, "a check does not move the progress");
    answers
}

fn run(
    template: &Template,
    plane: &DataPlane,
    progress: &mut Progress,
    at: &str,
    body: &Value,
) -> (Counts, Vec<Value>) {
    let session = template.session();
    let mut body = body.clone();
    let mut counts = Counts::default();
    let mut answers = Vec::new();
    loop {
        let resolved = resolve(
            template.name(),
            &session.spec(),
            &Request::read(&body).ok().unwrap(),
        )
        .ok()
        .unwrap();
        let batch = fetch(&session, plane, &resolved, progress, jst(at))
            .ok()
            .unwrap();
        let n = |key: &str| batch.answer[key].as_u64().unwrap();
        counts.calls += n("calls");
        counts.received += n("received");
        counts.rows += n("rows");
        counts.same += n("same");
        counts.unstamped += n("unstamped");
        counts.held += n("held");
        counts.ordinary = batch.answer["ordinary"] == json!(true);
        answers.push(batch.answer.clone());
        if let Some(next) = batch.progress {
            *progress = next;
        }
        if batch.answer["done"] == json!(true) {
            return (counts, answers);
        }
        // A check keeps no progress: like the CLI, it says where to go on from.
        if body["check"] == json!(true) {
            body["cursor"] = batch.answer["next_cursor"].clone();
        }
    }
}

/// The cutoff of the truth: rows published by then are the file's statements.
const CUTOFF: &str = "2026-03-31T00:00:00+09:00";

/// What the file says at the end: of each (code, period), the value of the row published last by
/// the cutoff. Rows are `code,date,published_at,value` (all written with +09:00).
fn file_says(csv: &str) -> BTreeMap<(String, String), f64> {
    let mut latest: BTreeMap<(String, String), (String, f64)> = BTreeMap::new();
    for line in csv.lines().filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = line.split(',').collect();
        let (code, day, published, value) = (f[0], f[1], f[2], f[3].parse::<f64>().unwrap());
        if published > CUTOFF {
            continue;
        }
        let key = (code.to_owned(), day.to_owned());
        if latest
            .get(&key)
            .is_none_or(|(at, _)| published >= at.as_str())
        {
            latest.insert(key, (published.to_owned(), value));
        }
    }
    latest.into_iter().map(|(k, (_, v))| (k, v)).collect()
}

/// What is true after the second intake (see the module doc).
#[derive(Debug, PartialEq, Eq)]
struct Truth {
    /// (code, period) cells whose shown value is not the file's, or that show nothing.
    stale: Vec<(String, String)>,
    /// Cells that show a value the file no longer has.
    extra: usize,
}

fn truth_of(plane: &DataPlane, relation: &str, csv_after: &str) -> Truth {
    let wanted = file_says(csv_after);
    let mut stale = Vec::new();
    let mut extra = 0;
    for code in CODES {
        let rows = shown(plane, relation, code, "03-31 00:00");
        for (period, _) in &rows {
            if !wanted.contains_key(&(code.to_owned(), period.clone())) {
                extra += 1;
            }
        }
        for ((c, period), value) in &wanted {
            if c != code {
                continue;
            }
            match rows.iter().find(|(p, _)| p == period) {
                Some((_, shown_value)) if (shown_value - value).abs() < 1e-9 => {}
                _ => stale.push((c.clone(), period.clone())),
            }
        }
    }
    Truth { stale, extra }
}

/// What a question shows of the four codes at an instant: for "did the past change".
fn snapshot(plane: &DataPlane, relation: &str, instant: &str) -> Vec<Vec<(String, f64)>> {
    CODES
        .iter()
        .map(|code| shown(plane, relation, code, instant))
        .collect()
}

struct Case {
    id: &'static str,
    what: &'static str,
    /// The file as the person has it after the change (the first intake took in `HANDS_ON`).
    after: String,
    by_hand: Option<(&'static str, &'static str)>,
    received: u64,
    rows: u64,
    same: u64,
    stale: &'static [(&'static str, &'static str)],
    extra: usize,
    past_changed: bool,
    /// What a check says after the second intake: (keys told, shown differently, shown nothing).
    check: (u64, u64, u64),
    /// The period read again by hand when the check finds a difference (from, to).
    refetch: Option<(&'static str, &'static str)>,
}

/// `HANDS_ON` with one row replaced (the whole line) by `new`, or removed when `new` is empty.
fn edit(old: &str, new: &str) -> String {
    assert!(
        HANDS_ON.contains(old),
        "the row to change is in the hands-on: {old}"
    );
    if new.is_empty() {
        HANDS_ON.replace(&format!("{old}\n"), "")
    } else {
        HANDS_ON.replace(old, new)
    }
}

fn cases() -> Vec<Case> {
    let last = "1301,2026-03-04,2026-03-04T16:00:00+09:00,11";
    let past = "1302,2026-03-02,2026-03-02T17:00:00+09:00,6";
    vec![
        Case {
            id: "C01",
            what: "the file is the same as the first time",
            after: HANDS_ON.to_owned(),
            by_hand: None,
            received: 1,
            rows: 0,
            same: 1,
            stale: &[],
            extra: 0,
            past_changed: false,
            check: (5, 0, 0),
            refetch: None,
        },
        Case {
            id: "C02",
            what: "a value of an earlier period is replaced (same publication time)",
            after: edit(past, "1302,2026-03-02,2026-03-02T17:00:00+09:00,60"),
            by_hand: None,
            received: 1,
            rows: 0,
            same: 1,
            stale: &[("1302", "2026-03-02")],
            extra: 0,
            past_changed: false,
            check: (5, 1, 0),
            refetch: Some(("2026-03-02", "2026-03-03")),
        },
        Case {
            id: "C03",
            what: "a value of an earlier period and a value of the last period are both replaced",
            after: edit(last, "1301,2026-03-04,2026-03-04T16:00:00+09:00,15")
                .replace(past, "1302,2026-03-02,2026-03-02T17:00:00+09:00,60"),
            by_hand: None,
            received: 1,
            rows: 1,
            same: 0,
            stale: &[("1302", "2026-03-02")],
            extra: 0,
            past_changed: false,
            check: (5, 1, 0),
            refetch: Some(("2026-03-02", "2026-03-03")),
        },
        Case {
            id: "C04",
            what: "a value of the last period is replaced (same publication time)",
            after: edit(last, "1301,2026-03-04,2026-03-04T16:00:00+09:00,15"),
            by_hand: None,
            received: 1,
            rows: 1,
            same: 0,
            stale: &[],
            extra: 0,
            past_changed: false,
            check: (5, 0, 0),
            refetch: None,
        },
        Case {
            id: "C05",
            what: "a row of an earlier period is added, published after the first intake",
            after: format!("{HANDS_ON}1304,2026-03-03,2026-03-05T10:00:00+09:00,30\n"),
            by_hand: None,
            received: 1,
            rows: 0,
            same: 1,
            stale: &[("1304", "2026-03-03")],
            extra: 0,
            past_changed: false,
            check: (6, 0, 1),
            refetch: Some(("2026-03-03", "2026-03-04")),
        },
        Case {
            id: "C06",
            what: "a new period is added",
            after: format!("{HANDS_ON}1302,2026-03-05,2026-03-05T16:00:00+09:00,8\n"),
            by_hand: None,
            received: 2,
            rows: 1,
            same: 1,
            stale: &[],
            extra: 0,
            past_changed: false,
            check: (6, 0, 0),
            refetch: None,
        },
        Case {
            id: "C07",
            what: "a row of the last period is added with a publication time that has not come",
            after: format!("{HANDS_ON}1301,2026-03-04,2099-01-01T00:00:00+09:00,99\n"),
            by_hand: None,
            received: 1,
            rows: 0,
            same: 1,
            stale: &[],
            extra: 0,
            past_changed: false,
            check: (5, 0, 0),
            refetch: None,
        },
        Case {
            id: "C08",
            what: "only the publication time of the last period's row is changed",
            after: edit(last, "1301,2026-03-04,2026-03-04T17:00:00+09:00,11"),
            by_hand: None,
            received: 1,
            rows: 0,
            same: 1,
            stale: &[],
            extra: 0,
            past_changed: false,
            check: (5, 0, 0),
            refetch: None,
        },
        Case {
            id: "C09",
            what: "a row of an earlier period is removed from the file",
            after: edit("1302,2026-03-03,2026-03-03T16:00:00+09:00,7", ""),
            by_hand: None,
            received: 1,
            rows: 0,
            same: 1,
            stale: &[],
            extra: 1,
            past_changed: false,
            check: (4, 0, 0),
            refetch: None,
        },
        Case {
            id: "C10",
            what: "the row of the last period is removed from the file (nothing is left to give)",
            after: edit(last, ""),
            by_hand: None,
            received: 0,
            rows: 0,
            same: 0,
            stale: &[],
            extra: 1,
            past_changed: false,
            check: (4, 0, 0),
            refetch: None,
        },
        Case {
            id: "C12",
            what: "an older statement of a row that was corrected later is replaced (the latest is the same)",
            after: edit(
                "1301,2026-03-02,2026-03-02T16:30:00+09:00,12",
                "1301,2026-03-02,2026-03-02T16:30:00+09:00,20",
            ),
            by_hand: None,
            received: 1,
            rows: 0,
            same: 1,
            stale: &[],
            extra: 0,
            past_changed: false,
            check: (5, 0, 0),
            refetch: None,
        },
        Case {
            id: "C11",
            what: "a value of an earlier period is replaced and that period is read again by hand",
            after: edit(
                "1302,2026-03-03,2026-03-03T16:00:00+09:00,7",
                "1302,2026-03-03,2026-03-03T16:00:00+09:00,70",
            ),
            by_hand: Some(("2026-03-03", "2026-03-04")),
            received: 1,
            rows: 1,
            same: 0,
            stale: &[],
            extra: 0,
            past_changed: true,
            check: (5, 0, 0),
            refetch: None,
        },
    ]
}

/// Whether the person was told, beyond the counts of the intake, that the file and what is shown differ:
/// the answers of the check run after the intake say some key is shown another way or not at all.
fn warned(_intake: &[Value], checked: &[Value]) -> bool {
    sum(checked, "differ") + sum(checked, "missing") > 0
}

fn warned_after(answers: &[Value]) -> bool {
    warned(&[], answers)
}

fn sum(answers: &[Value], key: &str) -> u64 {
    answers.iter().map(|a| a[key].as_u64().unwrap_or(0)).sum()
}

/// B2: the same place as the cases above after the second intake, and the period the check named
/// read again with `from_now`. Returns what is shown, what a backtest of the past trades, and
/// what a check says afterwards, before and after the read.
fn read_again_from_now(case: &Case) -> Value {
    let (from, to) = case.refetch.unwrap();
    let (_root, plane) = plane_with_prices(2);
    let sample = Template::new("my_daily", HANDS_ON);
    let relation = sample.relation();
    let mut progress = Progress::default();
    intake(&sample, &plane, &mut progress, "03-06 19:00", None);
    sample.rows(&case.after);
    intake(&sample, &plane, &mut progress, "03-07 19:00", case.by_hand);
    let analysis = |plane: &DataPlane| [10, 5].map(|n| trades(plane, Some((&relation, n))));
    let (past_before, trades_before) =
        (snapshot(&plane, &relation, "03-07 18:00"), analysis(&plane));
    let shown_before = snapshot(&plane, &relation, "03-31 00:00");
    let progress_before = progress.clone();
    let body = json!({"id": DATASET, "period_from": from, "period_to": to, "from_now": true});
    let (hand, _) = run(&sample, &plane, &mut progress, "03-07 20:00", &body);
    assert_eq!(
        progress, progress_before,
        "{}: a period read again keeps the progress",
        case.id
    );
    let after = truth_of(&plane, &relation, &case.after);
    let (_, again) = check_read(&sample, &plane, &progress, "03-07 20:30");
    assert!(
        after.stale.is_empty(),
        "{}: the file's values are shown after the read",
        case.id
    );
    assert_eq!(
        (sum(&again, "differ"), sum(&again, "missing")),
        (0, 0),
        "{}",
        case.id
    );
    assert_eq!(
        snapshot(&plane, &relation, "03-07 18:00"),
        past_before,
        "{}: the past stays",
        case.id
    );
    // The questions of the instants before the read stay as they were; those after it show the value.
    assert_eq!(
        analysis(&plane),
        trades_before,
        "{}: a backtest of the past stays",
        case.id
    );
    assert_ne!(
        snapshot(&plane, &relation, "03-31 00:00"),
        shown_before,
        "{}",
        case.id
    );
    json!({"rows_added_by_the_read": hand.rows, "past_instant_answers_changed": false,
        "backtest_of_the_past_changed": false, "readable_from_series_rows_after_the_read": true})
}

/// How many cases `cases()` has: a run that checks fewer is not a pass.
const CASES: usize = 12;

#[test]
fn the_cases_today() {
    assert_eq!(cases().len(), CASES);
    let (mut missed, mut false_alarms, mut positives) = (Vec::new(), Vec::new(), 0);
    let mut table = Vec::new();
    for case in cases() {
        let (_root, plane) = plane_with_prices(2);
        let sample = Template::new("my_daily", HANDS_ON);
        let relation = sample.relation();
        let mut progress = Progress::default();
        let (first, _) = intake(&sample, &plane, &mut progress, "03-06 19:00", None);
        assert_eq!(
            first.rows, 6,
            "{}: the first intake took the six rows in",
            case.id
        );
        let before = snapshot(&plane, &relation, "03-07 18:00");
        sample.rows(&case.after);
        let (second, answers) = intake(&sample, &plane, &mut progress, "03-07 19:00", case.by_hand);
        let truth = truth_of(&plane, &relation, &case.after);
        let past_changed = snapshot(&plane, &relation, "03-07 18:00") != before;
        let expected: Vec<(String, String)> = case
            .stale
            .iter()
            .map(|(c, p)| ((*c).to_owned(), (*p).to_owned()))
            .collect();
        assert_eq!(
            (
                second.received,
                second.rows,
                second.same,
                &truth.stale,
                truth.extra,
                past_changed
            ),
            (
                case.received,
                case.rows,
                case.same,
                &expected,
                case.extra,
                case.past_changed
            ),
            "{}: {}",
            case.id,
            case.what
        );
        assert_eq!((second.unstamped, second.held), (0, 0), "{}", case.id);
        // The check after the intake: what the provider says now against what is shown. It stores nothing.
        let stored_before = (
            plane
                .open_view()
                .unwrap()
                .declared(&relation)
                .map(|d| d.rows()),
            snapshot(&plane, &relation, "03-31 00:00"),
        );
        let (_, checked) = check_read(&sample, &plane, &progress, "03-07 19:30");
        assert_eq!(
            stored_before,
            (
                plane
                    .open_view()
                    .unwrap()
                    .declared(&relation)
                    .map(|d| d.rows()),
                snapshot(&plane, &relation, "03-31 00:00"),
            ),
            "{}: a check stores nothing",
            case.id
        );
        assert_eq!(
            (
                sum(&checked, "checked"),
                sum(&checked, "differ"),
                sum(&checked, "missing")
            ),
            case.check,
            "{}: what the check says",
            case.id
        );
        assert_eq!(sum(&checked, "rows"), 0);
        let warned = warned(&answers, &checked);
        let stale = !truth.stale.is_empty();
        positives += usize::from(stale);
        if stale && !warned {
            missed.push(case.id);
        }
        if !stale && warned {
            false_alarms.push(case.id);
        }
        // B: the person follows what the check says and reads the period again by hand; then the
        // truth, the check and the analysis (QQL `series_rows`, a strategy's `import alt`) are
        // looked at. What this does to the past is written down: a period read by hand is read
        // from its publication, so what a question showed for an earlier instant changes.
        let refetched = case.refetch.map(|(from, to)| {
            let analysis = |plane: &DataPlane| [10, 5].map(|n| trades(plane, Some((&relation, n))));
            let (analysis_before, shown_before) =
                (analysis(&plane), snapshot(&plane, &relation, "03-31 00:00"));
            let (hand, _) = intake(
                &sample,
                &plane,
                &mut progress,
                "03-07 20:00",
                Some((from, to)),
            );
            let after = truth_of(&plane, &relation, &case.after);
            let (_, again) = check_read(&sample, &plane, &progress, "03-07 20:30");
            assert!(
                after.stale.is_empty(),
                "{}: the file's values are shown after the read",
                case.id
            );
            assert_eq!(
                (sum(&again, "differ"), sum(&again, "missing")),
                (0, 0),
                "{}: the check is clean after the read",
                case.id
            );
            assert!(!warned_after(&again), "{}", case.id);
            let past_changed = snapshot(&plane, &relation, "03-07 18:00") != before;
            (
                hand.rows,
                analysis_before,
                analysis(&plane),
                shown_before != snapshot(&plane, &relation, "03-31 00:00"),
                past_changed,
            )
        });
        if let Some((rows, analysis_before, analysis_after, shown_changed, past)) = &refetched {
            // The read added the rows that differed, and the questions show them (and, for the
            // decisions that read them, the trades follow); the earlier instant changed too.
            assert!(*rows >= 1 && *shown_changed && *past, "{}", case.id);
            if case.id == "C02" || case.id == "C03" {
                assert_eq!(
                    analysis_before,
                    &[[1, 0, 0, 0], [1, 1, 0, 0]],
                    "{}",
                    case.id
                );
                assert_eq!(analysis_after, &[[1, 1, 0, 0], [1, 1, 0, 0]], "{}", case.id);
            }
        }
        if let Ok(dir) = std::env::var("CASES_OUT") {
            std::fs::write(
                Path::new(&dir).join(format!("{}.csv", case.id)),
                format!("code,date,published_at,value\n{}", case.after),
            )
            .unwrap();
        }
        table.push(json!({"case": case.id, "what": case.what, "host": {
            "calls": second.calls, "received": second.received, "rows": second.rows,
            "same": second.same, "ordinary": second.ordinary},
            "true": {"stale": truth.stale.len(), "extra": truth.extra, "past_changed": past_changed},
            "check": {"checked": sum(&checked, "checked"), "differ": sum(&checked, "differ"), "missing": sum(&checked, "missing"),
                "examples": checked.iter().flat_map(|a| a["examples"].as_array().cloned().unwrap_or_default()).collect::<Vec<_>>(),
                "asked_by_the_intake": answers.last().map(|a| a["asked"].clone())},
            "A_intake_alone_reflects": !stale,
            "B2_read_again_from_now": case.refetch.map(|_| read_again_from_now(&case)),
            "B_after_following_the_check": refetched.as_ref().map(|(rows, before, after, _, past)| json!({
                "rows_added_by_the_read": rows, "trades_before": before, "trades_after": after,
                "past_instant_answers_changed": past})),
            }));
    }
    println!("{}", serde_json::to_string_pretty(&table).unwrap());
    println!(
        "score: cases {CASES}, stale cases {positives}, missed {missed:?}, false alarms {false_alarms:?}"
    );
    assert_eq!(
        (positives, missed.len(), false_alarms.len()),
        (3, 0, 0),
        "the check says what is different"
    );
}

// ---- the measurement ----

fn var(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// The peak resident memory of this process so far, in KiB (Linux `VmHWM`); 0 where unknown.
fn peak_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|text| {
            text.lines().find_map(|l| {
                l.strip_prefix("VmHWM:")
                    .map(|v| v.trim().trim_end_matches(" kB").trim().to_owned())
            })
        })
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn tree_bytes(path: &Path) -> u64 {
    std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| {
            let p = entry.path();
            if p.is_dir() {
                tree_bytes(&p)
            } else {
                entry.metadata().map(|m| m.len()).unwrap_or(0)
            }
        })
        .sum()
}

/// `2024-01-01` plus `n` days (proleptic Gregorian, civil-from-days).
fn day(n: i64) -> String {
    let z = 19723 + n + 719468; // 2024-01-01 is day 19723 since 1970-01-01
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}", if m <= 2 { y + 1 } else { y }, m, d)
}

/// The rows of days `from..to` for `codes` codes: one row per code and day, published at 16:00 JST
/// of the day, the value a fixed function of the two (`bumped`: one more on that day, a correction).
fn generated(codes: u64, from: u64, to: u64, bumped: Option<u64>) -> String {
    generated_many(codes, from, to, &bumped.into_iter().collect::<Vec<_>>())
}

fn generated_many(codes: u64, from: u64, to: u64, bumped: &[u64]) -> String {
    let mut out = String::new();
    for d in from..to {
        let date = day(d as i64);
        for c in 0..codes {
            let bump = u64::from(bumped.contains(&d));
            out.push_str(&format!(
                "{},{date},{date}T16:00:00+09:00,{}\n",
                1000 + c,
                (c * 31 + d * 7 + bump) % 997
            ));
        }
    }
    out
}

fn provider_stats(template: &Template) -> Value {
    let path = template.dir.path().join("stats.json");
    for _ in 0..100 {
        if let Ok(text) = std::fs::read_to_string(&path) {
            let _ = std::fs::remove_file(&path);
            return serde_json::from_str(&text).unwrap_or(Value::Null);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Value::Null
}

#[test]
#[ignore = "a measurement, not a check: CSV_CODES=100 CSV_DAYS=100 cargo test … measure_current -- --ignored --nocapture"]
fn measure_current() {
    let (codes, days) = (var("CSV_CODES", 100), var("CSV_DAYS", 100));
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    // The handed-out sample (no cursor, 1000 rows at most) with CSV_SAMPLE=1; otherwise the measurement copy.
    let file = if var("CSV_SAMPLE", 0) == 1 {
        "provider.py"
    } else {
        "provider_paged.py"
    };
    let sample = Template::from_source(
        "my_daily",
        "1000,2024-01-01,2024-01-01T16:00:00+09:00,1\n",
        file,
    );
    let csv = |from: u64, to: u64, bumped: Option<u64>| {
        std::fs::write(
            sample.dir.path().join("data.csv"),
            format!(
                "code,date,published_at,value\n{}",
                generated(codes, from, to, bumped)
            ),
        )
        .unwrap();
    };
    let mut progress = Progress::default();
    let mut report = Vec::new();
    // How a stage reads: the ordinary intake, a check (reads, compares, stores nothing), or a period read by hand.
    enum How<'a> {
        Ordinary,
        Check,
        CheckSpan(&'a str, &'a str),
        ByHand(&'a str, &'a str),
    }
    let mut phase = |name: &str, at: &str, csv_rows: u64, progress: &mut Progress, how: How| {
        let (before_bytes, started) = (tree_bytes(root.path()), Instant::now());
        let (counts, answers) = match how {
            How::Ordinary => intake(&sample, &plane, progress, at, None),
            How::Check => check_read(&sample, &plane, progress, at),
            How::CheckSpan(from, to) => check_read_span(&sample, &plane, progress, at, from, to),
            How::ByHand(from, to) => intake(&sample, &plane, progress, at, Some((from, to))),
        };
        let host_ms = started.elapsed().as_millis() as u64;
        if name == "first" {
            assert_eq!(
                counts.rows, csv_rows,
                "the first intake took in every row of the file"
            );
        }
        let line = json!({"phase": name, "codes": codes, "days": days, "csv_rows": csv_rows,
            "host_ms": host_ms, "host_peak_rss_kb_so_far": peak_kb(),
            "calls": counts.calls, "received": counts.received, "added": counts.rows, "same": counts.same,
            "checked": sum(&answers, "checked"), "differ": sum(&answers, "differ"), "missing": sum(&answers, "missing"),
            "plane_grew_bytes": tree_bytes(root.path()) - before_bytes,
            "provider": provider_stats(&sample)});
        println!("{line}");
        report.push(line);
        (counts, answers)
    };
    csv(0, days, None);
    phase(
        "first",
        "06-01 19:00",
        codes * days,
        &mut progress,
        How::Ordinary,
    );
    phase(
        "ordinary_nothing_new",
        "06-02 19:00",
        codes * days,
        &mut progress,
        How::Ordinary,
    );
    // The last day corrected (the same number of rows), then, where the provider takes more rows, a new day.
    csv(0, days, Some(days - 1));
    phase(
        "ordinary_last_day_corrected",
        "06-03 19:00",
        codes * days,
        &mut progress,
        How::Ordinary,
    );
    let mut rows_now = days;
    if var("CSV_SAMPLE", 0) != 1 {
        csv(0, days + 1, Some(days - 1));
        rows_now = days + 1;
        phase(
            "ordinary_one_new_day",
            "06-04 19:00",
            codes * (days + 1),
            &mut progress,
            How::Ordinary,
        );
    }
    // Re-fetch: a day in the middle of the file is corrected (the last day's correction stays).
    let all = codes * rows_now;
    let mid = days / 2;
    let (_, clean) = phase(
        "check_nothing_changed",
        "06-05 19:00",
        all,
        &mut progress,
        How::Check,
    );
    assert_eq!((sum(&clean, "differ"), sum(&clean, "missing")), (0, 0));
    std::fs::write(
        sample.dir.path().join("data.csv"),
        format!(
            "code,date,published_at,value\n{}",
            generated_many(codes, 0, rows_now, &[days - 1, mid])
        ),
    )
    .unwrap();
    let (daily, _) = phase(
        "ordinary_after_earlier_day_corrected",
        "06-06 19:00",
        all,
        &mut progress,
        How::Ordinary,
    );
    assert_eq!(
        daily.rows, 0,
        "the daily intake does not ask the earlier day"
    );
    let (_, found) = phase(
        "check_earlier_day_corrected",
        "06-06 20:00",
        all,
        &mut progress,
        How::Check,
    );
    assert_eq!(
        sum(&found, "differ"),
        codes,
        "the check names the corrected day"
    );
    let (from, to) = (day(mid as i64), day(mid as i64 + 1));
    // The same check over the corrected day alone: finds the same difference, and reads that day only.
    let (_, narrow) = phase(
        "check_corrected_day_only",
        "06-06 20:30",
        codes,
        &mut progress,
        How::CheckSpan(&from, &to),
    );
    assert_eq!(
        sum(&narrow, "differ"),
        codes,
        "the check over one day names it too"
    );
    let (hand, _) = phase(
        "refetch_that_day_by_hand",
        "06-06 21:00",
        codes,
        &mut progress,
        How::ByHand(&from, &to),
    );
    assert_eq!(hand.rows, codes, "the read by hand adds the corrected rows");
    let (_, after) = phase(
        "check_after_refetch",
        "06-06 22:00",
        all,
        &mut progress,
        How::Check,
    );
    assert_eq!((sum(&after, "differ"), sum(&after, "missing")), (0, 0));
    assert!(!report.is_empty());
}

fn case(id: &str) -> Case {
    cases().into_iter().find(|c| c.id == id).unwrap()
}

#[test]
fn a_check_before_the_first_intake_says_nothing_is_shown() {
    let (_root, plane) = plane_with_prices(2);
    let sample = Template::new("my_daily", HANDS_ON);
    let progress = Progress::default();
    let (_, checked) = check_read(&sample, &plane, &progress, "03-06 18:00");
    assert_eq!(
        (
            sum(&checked, "checked"),
            sum(&checked, "agree"),
            sum(&checked, "differ"),
            sum(&checked, "missing")
        ),
        (5, 0, 0, 5)
    );
    assert!(
        plane
            .open_view()
            .unwrap()
            .declared(&sample.relation())
            .is_none(),
        "nothing is stored"
    );
}

#[test]
fn a_value_that_goes_back_is_told_and_read_again() {
    // A: the file is changed (C02), read again, and changed back: what is shown is the changed value.
    let changed = case("C02");
    let (_root, plane) = plane_with_prices(2);
    let sample = Template::new("my_daily", HANDS_ON);
    let mut progress = Progress::default();
    intake(&sample, &plane, &mut progress, "03-06 19:00", None);
    sample.rows(&changed.after);
    intake(&sample, &plane, &mut progress, "03-07 19:00", None);
    let (from, to) = changed.refetch.unwrap();
    intake(
        &sample,
        &plane,
        &mut progress,
        "03-07 20:00",
        Some((from, to)),
    );
    let (_, same) = check_read(&sample, &plane, &progress, "03-07 20:10");
    assert_eq!((sum(&same, "differ"), sum(&same, "missing")), (0, 0));
    sample.rows(HANDS_ON);
    let (_, back) = check_read(&sample, &plane, &progress, "03-07 21:00");
    assert_eq!(
        (sum(&back, "differ"), sum(&back, "missing")),
        (1, 0),
        "the file went back, what is shown did not"
    );
    let (hand, _) = intake(
        &sample,
        &plane,
        &mut progress,
        "03-07 22:00",
        Some((from, to)),
    );
    assert_eq!(
        hand.rows, 1,
        "the old value is a new statement after the changed one"
    );
    let (_, again) = check_read(&sample, &plane, &progress, "03-07 22:10");
    assert_eq!((sum(&again, "differ"), sum(&again, "missing")), (0, 0));
    assert!(
        truth_of(&plane, &sample.relation(), HANDS_ON)
            .stale
            .is_empty()
    );
}

#[test]
fn from_now_needs_a_period_and_is_not_a_check() {
    for body in [
        json!({"id": DATASET, "from_now": true}),
        json!({"id": DATASET, "from_now": true, "check": true, "period_from": "2026-03-02"}),
    ] {
        assert!(Request::read(&body).is_err(), "{body}");
    }
    assert!(
        Request::read(&json!({"id": DATASET, "from_now": true, "period_from": "2026-03-02"}))
            .is_ok()
    );
}

#[test]
fn the_check_names_the_span_to_read_again_and_reading_that_span_from_now_settles_it() {
    // C02: an earlier day's value is changed. The check names the first and the last period that differ and
    // the day after the last (`period_to` is exclusive): the very span the case reads again by hand.
    let changed = case("C02");
    let (_root, plane) = plane_with_prices(2);
    let sample = Template::new("my_daily", HANDS_ON);
    let mut progress = Progress::default();
    intake(&sample, &plane, &mut progress, "03-06 19:00", None);
    let (_, clean) = check_read(&sample, &plane, &progress, "03-06 19:10");
    assert!(
        clean.iter().all(|a| a["differ_span"].is_null()),
        "nothing differs, no span"
    );
    sample.rows(&changed.after);
    intake(&sample, &plane, &mut progress, "03-07 19:00", None);
    let (_, checked) = check_read(&sample, &plane, &progress, "03-07 19:10");
    let span = checked.last().unwrap()["differ_span"].clone();
    let (from, to) = changed.refetch.unwrap();
    assert_eq!(
        (span["from"].as_str(), span["to"].as_str()),
        (Some(from), Some(to)),
        "{span}"
    );
    // The span read again from now: nothing differs afterwards.
    let before = snapshot(&plane, &sample.relation(), "03-07 18:00");
    let body = json!({"id": DATASET, "period_from": from, "period_to": to, "from_now": true});
    run(&sample, &plane, &mut progress, "03-07 20:00", &body);
    let (_, after) = check_read(&sample, &plane, &progress, "03-07 20:10");
    assert_eq!((sum(&after, "differ"), sum(&after, "missing")), (0, 0));
    assert_eq!(
        snapshot(&plane, &sample.relation(), "03-07 18:00"),
        before,
        "an earlier instant keeps its answer"
    );
}

#[test]
fn a_check_read_in_several_calls_names_a_span_that_covers_the_differences_of_all_of_them() {
    // The Service reads a check in calls of at most ten seconds, and each call says the span it found. A file
    // that takes more than one call (small pages, so that few rows are enough), with a difference near its
    // start and one near its end: the first call has the first, the last the other, and the span the CLI
    // gives from all of them covers both.
    let (codes, days) = (10, 120);
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let sample = Template::from_source(
        "my_daily",
        "1000,2024-01-01,2024-01-01T16:00:00+09:00,1\n",
        "provider_paged.py",
    );
    let page = sample.dir.path().join("provider.py");
    let text = std::fs::read_to_string(&page).unwrap();
    assert!(text.contains("PAGE = 2000"));
    std::fs::write(&page, text.replace("PAGE = 2000", "PAGE = 100")).unwrap();
    let write = |bumped: &[u64]| {
        std::fs::write(
            sample.dir.path().join("data.csv"),
            format!(
                "code,date,published_at,value\n{}",
                generated_many(codes, 0, days, bumped)
            ),
        )
        .unwrap();
    };
    let mut progress = Progress::default();
    write(&[]);
    intake(&sample, &plane, &mut progress, "06-01 19:00", None);
    write(&[3, 115]);
    let (_, answers) = check_read(&sample, &plane, &progress, "06-02 19:00");
    assert!(answers.len() >= 2, "the file takes more than one call");
    let spans: Vec<&Value> = answers
        .iter()
        .map(|a| &a["differ_span"])
        .filter(|s| !s.is_null())
        .collect();
    assert!(
        spans.len() >= 2,
        "both ends are found, in different calls: {spans:?}"
    );
    assert_ne!(spans[0], spans[spans.len() - 1]);
    let mut all = Value::Null;
    for answer in &answers {
        crate::provider_cli::merge_span(&mut all, &answer["differ_span"]);
    }
    assert_eq!(
        (
            all["from"].as_str(),
            all["last"].as_str(),
            all["to"].as_str()
        ),
        (
            Some(day(3).as_str()),
            Some(day(115).as_str()),
            Some(day(116).as_str())
        ),
        "{all}"
    );
    assert_eq!(sum(&answers, "differ"), 2 * codes);
}

#[test]
fn an_ordinary_intake_after_a_check_still_takes_in_the_rows_it_has_not_taken_in() {
    // One code, three periods taken in; then the file replaces 03-04 (same publication time, so an
    // ordinary intake does not ask for it) and gains 03-06, which nothing has taken in yet. A check
    // (of the whole file, or of a span) tells both and leaves the progress and the data alone; the
    // ordinary intake after it takes in 03-06, not 03-04; the check after that still tells 03-04.
    let row = |day: &str, value: u32| {
        format!("1301,2026-03-{day},2026-03-{day}T16:00:00+09:00,{value}\n")
    };
    let first = format!("{}{}{}", row("03", 7), row("04", 8), row("05", 9));
    let second = format!(
        "{}{}{}{}",
        row("03", 7),
        row("04", 80),
        row("05", 9),
        row("06", 10)
    );
    for span in [None, Some(("2026-03-04", "2026-03-07"))] {
        let (_root, plane) = plane_with_prices(2);
        let sample = Template::new("my_daily", &first);
        let relation = sample.relation();
        let mut progress = Progress::default();
        // 1. The first intake: three rows, the last period 03-05.
        let (took, _) = intake(&sample, &plane, &mut progress, "03-05 19:00", None);
        assert_eq!(took.rows, 3, "{span:?}");
        let kept = progress.clone();
        let shown_first = at(&[
            ("2026-03-03", 7.0),
            ("2026-03-04", 8.0),
            ("2026-03-05", 9.0),
        ]);
        assert_eq!(shown(&plane, &relation, "1301", "03-31 00:00"), shown_first);
        // 2. The file changes.
        sample.rows(&second);
        // 3. The check: 03-04 differs, 03-06 is not shown; nothing is stored, the progress is as it was.
        let rows_before = plane
            .open_view()
            .unwrap()
            .declared(&relation)
            .map(|d| d.rows());
        let (_, checked) = match span {
            None => check_read(&sample, &plane, &progress, "03-06 19:00"),
            Some((from, to)) => {
                check_read_span(&sample, &plane, &progress, "03-06 19:00", from, to)
            }
        };
        assert_eq!(
            (
                sum(&checked, "differ"),
                sum(&checked, "missing"),
                sum(&checked, "rows")
            ),
            (1, 1, 0),
            "{span:?}"
        );
        assert_eq!(
            plane
                .open_view()
                .unwrap()
                .declared(&relation)
                .map(|d| d.rows()),
            rows_before,
            "{span:?}: a check stores nothing"
        );
        assert_eq!(progress, kept, "{span:?}: and keeps the progress");
        assert_eq!(
            shown(&plane, &relation, "1301", "03-31 00:00"),
            shown_first,
            "{span:?}"
        );
        // 4. The ordinary intake: it asks from the last period it read (03-05), so it takes in the
        // one row it has not taken in (03-06) and not the replaced value of 03-04.
        let (took, _) = intake(&sample, &plane, &mut progress, "03-06 19:00", None);
        assert!(took.ordinary, "{span:?}");
        assert_eq!(
            (took.rows, took.same),
            (1, 1),
            "{span:?}: 03-06 is new, 03-05 is the same"
        );
        assert_ne!(progress, kept, "{span:?}: the progress goes on to 03-06");
        assert_eq!(
            shown(&plane, &relation, "1301", "03-31 00:00"),
            at(&[
                ("2026-03-03", 7.0),
                ("2026-03-04", 8.0),
                ("2026-03-05", 9.0),
                ("2026-03-06", 10.0)
            ]),
            "{span:?}: 03-06 is shown, 03-04 is as it was"
        );
        // 5. The check again: 03-04 is still told; 03-06 is shown now.
        let (_, again) = check_read(&sample, &plane, &progress, "03-06 20:00");
        assert_eq!(
            (
                sum(&again, "checked"),
                sum(&again, "differ"),
                sum(&again, "missing")
            ),
            (4, 1, 0),
            "{span:?}"
        );
    }
}

#[test]
fn a_check_names_at_most_five_examples_however_many_keys_differ() {
    // One code, eight days taken in; then the first `n` days are replaced (one more in the value).
    // The check counts all `n` and names five at most; with five or fewer it names each.
    for n in [1_u64, 4, 5, 6, 8] {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let sample = Template::new("my_daily", &generated(1, 0, 8, None));
        let mut progress = Progress::default();
        intake(&sample, &plane, &mut progress, "06-01 19:00", None);
        sample.rows(&generated_many(1, 0, 8, &(0..n).collect::<Vec<_>>()));
        let (_, answers) = check_read(&sample, &plane, &progress, "06-02 19:00");
        assert_eq!(answers.len(), 1, "one call is enough for eight rows");
        assert_eq!(sum(&answers, "checked"), 8);
        assert_eq!(sum(&answers, "differ"), n, "n = {n}");
        let examples = answers[0]["examples"].as_array().unwrap();
        assert_eq!(examples.len() as u64, n.min(5), "n = {n}");
    }
}
