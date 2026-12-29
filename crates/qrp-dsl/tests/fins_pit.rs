//! 決算の開示が日次の取り込みを通って判断に届くまでの一続き（合成の1系列）。
//!
//! 取り込みは1営業日ずつ、前の営業日と当日を作り直す（docs/spec/data.md §4.10）。この試験は
//! その回を営業日ごとに繰り返し、各回のあとの view で `equity_bar` の欄を読んで、次を確かめる:
//!
//! - 速報が遅れて取れても、後の回が直す日は「開示の時刻で効く日」だけ（`rewritten_from`）。
//!   それより前の判断は変わらない。
//! - 訂正（新しい DiscNo）は、取れた回から次の開示として効く。
//! - 時刻のない開示は推測で埋めず、次の営業日から効く。
//! - 取り下げられた開示は、次の回で消え、その日の値が元に戻る。
//! - 同じ応答をもう一度取り込んでも何も公開されない（重複しない）。
//!
//! 値は全部合成。実データ・J-Quants の値は使わない。

mod common;

use common::*;
use qrp_data::{DataPlane, Date, Publication, View};
use serde_json::{Value, json};

/// A statement of the full year to 2024-03-31 with `eps`.
fn statement(date: &str, time: &str, number: &str, eps: &str) -> Value {
    json!({"Code": "72030", "DiscDate": date, "DiscTime": time, "DiscNo": number,
           "DocType": "FYFinancialStatements_Consolidated_JP", "CurPerType": "FY",
           "CurFYEn": "2024-03-31", "NxtFYEn": "2025-03-31", "Sales": "1200", "OP": "121",
           "NP": "60", "EPS": eps})
}

/// A disclosure and the runs (sessions) whose fetch gets it, from the first to the last.
struct Served {
    row: Value,
    first: &'static str,
    last: &'static str,
}

impl Served {
    fn on(&self, on: Date, run: Date) -> bool {
        self.row["DiscDate"] == on.to_string() && (day(self.first)..=day(self.last)).contains(&run)
    }
}

fn answer(all: &[Served], on: Date, run: Date) -> Vec<u8> {
    let rows: Vec<&Value> = all
        .iter()
        .filter(|s| s.on(on, run))
        .map(|s| &s.row)
        .collect();
    json!({ "data": rows }).to_string().into_bytes()
}

/// The disclosures of the tests: 速報 fetched a day late, a 訂正, one given to one run only,
/// and one without a time.
fn disclosures() -> [Served; 4] {
    [
        // The 速報 of Thursday 04-25 at 14:30, which the fetch of that day did not get: the
        // run of 04-26 does.
        Served {
            row: statement("2024-04-25", "14:30", "1", "6"),
            first: "2024-04-26",
            last: "2099-01-01",
        },
        // A 訂正 (a new DiscNo for the same year) on Tuesday 04-30 at 13:00, got on the day.
        Served {
            row: statement("2024-04-30", "13:00", "2", "7"),
            first: "2024-04-30",
            last: "2099-01-01",
        },
        // A disclosure without a time on Monday 05-06: in effect from the next session.
        Served {
            row: statement("2024-05-06", "", "3", "9"),
            first: "2024-05-06",
            last: "2099-01-01",
        },
        // One the source gives on 05-08 and no longer from the next day.
        Served {
            row: statement("2024-05-08", "14:00", "4", "99"),
            first: "2024-05-08",
            last: "2024-05-08",
        },
    ]
}

/// The eps of each session: a value, or the reason it is not known.
type Eps = Vec<Result<f64, String>>;

/// The eps of each session up to session `upto`, as the view gives it.
fn eps_series(view: &View, sessions: &[Date], upto: usize) -> Eps {
    let out = &run(
        view,
        "input primary c: equity_bar\nc.eps",
        sessions[0],
        sessions[upto],
        &["JP_7203"],
    )[0];
    (0..=upto)
        .map(|t| match out.values[t] {
            Some(v) if out.reasons[t].is_none() => Ok(v),
            _ => Err(out.reasons[t].unwrap_or("none").to_owned()),
        })
        .collect()
}

/// The run of session `k`: the daily fetch builds its session and the one before again,
/// from the answers of every day since the session before that. Returns the earliest day the
/// publish rewrote. The same answers once more publish nothing.
fn daily_run(plane: &DataPlane, all: &[Served], sessions: &[Date], k: usize) -> Option<Date> {
    let (run_day, s0) = (sessions[k], sessions[0]);
    let prior = k.checked_sub(1).map(|j| sessions[j]);
    let before = k.checked_sub(2).map(|j| sessions[j]);
    let mut steps = Vec::new();
    if let (Some(prior), Some(before)) = (prior, before) {
        steps.push((prior, Some(before)));
    }
    steps.push((run_day, prior));
    let first = before.or(prior).unwrap_or(s0);
    let bodies: Vec<Vec<u8>> = (first.0..=run_day.0)
        .map(|d| answer(all, Date(d), run_day))
        .collect();
    let bodies: Vec<&[u8]> = bodies.iter().map(Vec::as_slice).collect();
    let announced: Vec<Vec<u8>> = (first.0..=run_day.0)
        .map(|_| json!({ "data": [] }).to_string().into_bytes())
        .collect();
    let announced: Vec<&[u8]> = announced.iter().map(Vec::as_slice).collect();

    let mut ingest = plane.ingest().unwrap();
    ingest.add_fins(&bodies, &announced, &steps).unwrap();
    let rewritten = match ingest.publish().unwrap() {
        Publication::Published { rewritten_from, .. } => rewritten_from,
        Publication::Unchanged => None,
    };

    // The same answers again change nothing and add nothing.
    let mut again = plane.ingest().unwrap();
    again.add_fins(&bodies, &announced, &steps).unwrap();
    assert_eq!(
        again.publish().unwrap(),
        Publication::Unchanged,
        "{run_day}"
    );

    rewritten
}

#[test]
fn a_late_fetched_corrected_and_withdrawn_disclosure_reaches_the_judgment_day_by_day() {
    // 2024-04-22 (Mon) .. 2024-05-10 (Fri), weekdays only.
    let mut w = World::new("2024-04-22", "2024-05-10");
    let sessions = w.sessions.clone();
    w.closes("72030", &vec![Some(1000.0); sessions.len()]);
    w.classify("72030", Some("3700"));
    let (root, _empty) = w.open();

    let all = disclosures();

    let plane = DataPlane::new(root.path());
    let series = |upto: usize| eps_series(&plane.open_view().unwrap(), &sessions, upto);

    let mut previous: Vec<Result<f64, String>> = Vec::new();
    let mut rewrites = Vec::new();
    let mut by_run = Vec::new();
    for (k, &run_day) in sessions.iter().enumerate() {
        let rewritten = daily_run(&plane, &all, &sessions, k);
        rewrites.push(rewritten);

        let now = series(k);
        // The judgments of the days before the earliest rewritten day (or before this run's
        // own day) are what the run before gave.
        let cut = rewritten.map_or(k, |d| sessions.iter().position(|s| *s == d).unwrap());
        assert_eq!(
            now[..cut.min(previous.len())],
            previous[..cut.min(previous.len())],
            "{run_day}"
        );
        by_run.push(now.clone());
        previous = now;
    }

    let index = |date: &str| sessions.iter().position(|d| *d == day(date)).unwrap();
    let eps = |at: usize, run: &str| by_run[index(run)][at].clone();
    let missing = |v: Result<f64, String>| v.is_err();

    // Nothing is known before Thursday's 速報; the run of 04-25 did not get it.
    assert!(missing(eps(index("2024-04-24"), "2024-04-24")));
    assert!(missing(eps(index("2024-04-25"), "2024-04-25")));
    // The run of 04-26 gets it late: it takes effect on 04-25, the day it was disclosed
    // (案A), and only that day is rewritten.
    assert_eq!(eps(index("2024-04-25"), "2024-04-26"), Ok(6.0));
    assert_eq!(eps(index("2024-04-26"), "2024-04-26"), Ok(6.0));
    assert_eq!(rewrites[index("2024-04-26")], Some(day("2024-04-25")));
    // The 訂正 takes effect from the day it was got; the days before keep the 速報.
    assert_eq!(eps(index("2024-04-29"), "2024-04-30"), Ok(6.0));
    assert_eq!(eps(index("2024-04-30"), "2024-04-30"), Ok(7.0));
    // A disclosure without a time is not in effect on its own day, only from the next.
    assert_eq!(eps(index("2024-05-06"), "2024-05-06"), Ok(7.0));
    assert_eq!(eps(index("2024-05-07"), "2024-05-07"), Ok(9.0));
    // A disclosure the source gives for one run only: in effect on its day for that run,
    // gone from the next (the day before it is rewritten), and the earlier value is back.
    assert_eq!(eps(index("2024-05-08"), "2024-05-08"), Ok(99.0));
    assert_eq!(eps(index("2024-05-08"), "2024-05-09"), Ok(9.0));
    assert_eq!(rewrites[index("2024-05-09")], Some(day("2024-05-08")));
    // The last run's view is what every disclosure, as finally served, gives.
    let last = by_run.last().unwrap();
    let expected: Vec<Result<f64, String>> = sessions
        .iter()
        .map(|d| {
            if *d < day("2024-04-25") {
                Err("MISSING_ROW".to_owned())
            } else if *d < day("2024-04-30") {
                Ok(6.0)
            } else if *d < day("2024-05-07") {
                Ok(7.0)
            } else {
                Ok(9.0)
            }
        })
        .collect();
    assert_eq!(
        last.iter().map(|v| v.is_ok()).collect::<Vec<_>>(),
        expected.iter().map(|v| v.is_ok()).collect::<Vec<_>>()
    );
    for (t, (a, b)) in last.iter().zip(&expected).enumerate() {
        if let (Ok(a), Ok(b)) = (a, b) {
            assert!((a - b).abs() < 1e-9, "day {t}: {last:?}");
        }
    }
}

/// A view opened at a run and kept open reads what that run's decisions read, whatever later
/// runs publish: the 04-25 decision still has no 速報, and the 05-08 decision still has the
/// disclosure the source later stopped giving. A view nobody holds is not kept: the publish
/// after it removes its manifest and files (`collect_garbage` in qrp-data's ingest), so
/// this holds only for a view held open in the process (docs/spec/data.md §4.6).
#[test]
fn a_view_held_open_keeps_the_judgments_of_its_run() {
    let mut w = World::new("2024-04-22", "2024-05-10");
    let sessions = w.sessions.clone();
    w.closes("72030", &vec![Some(1000.0); sessions.len()]);
    w.classify("72030", Some("3700"));
    let (root, _empty) = w.open();
    let all = disclosures();
    let plane = DataPlane::new(root.path());
    let index = |date: &str| sessions.iter().position(|d| *d == day(date)).unwrap();

    let mut held: Vec<(usize, View, Eps)> = Vec::new();
    for k in 0..sessions.len() {
        daily_run(&plane, &all, &sessions, k);
        // The runs whose decisions are replayed later: 04-25 and 05-08.
        if k == index("2024-04-25") || k == index("2024-05-08") {
            let view = plane.open_view().unwrap();
            let then = eps_series(&view, &sessions, k);
            held.push((k, view, then));
        }
    }
    assert_eq!(held.len(), 2);
    // The numbers of the views differ from the last one.
    let last = plane.open_view().unwrap().number();
    for (k, view, then) in &held {
        assert!(view.number() < last);
        assert_eq!(&eps_series(view, &sessions, *k), then, "run {k}");
    }
    // 04-25 had no 速報; 05-08 had the 99 that the current view no longer has.
    assert!(held[0].2[index("2024-04-25")].is_err());
    assert_eq!(held[1].2[index("2024-05-08")], Ok(99.0));
    let now = eps_series(&plane.open_view().unwrap(), &sessions, sessions.len() - 1);
    assert_eq!(now[index("2024-04-25")], Ok(6.0));
    assert_eq!(now[index("2024-05-08")], Ok(9.0));
}
