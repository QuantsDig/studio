//! A Preview that starts in the middle of the Data Plane, with an RSI from `wilder_mean`
//! with `start=` (a prefix from the calendar's second session) as the Entry score and the
//! Exit of held instruments: whatever the window budget, with or without the derived
//! store, on one lane or four, its result, day events and area cells are those of the same
//! Preview read as one window without the store. The window budget of 7 months makes the
//! period one block of the area while the evaluation's grid (from the prefix's start) is
//! split inside the period: its windows must still be written at their place in the
//! area's blocks (a regression of the month windows, where a held instrument's Exit was
//! read from another instrument's cells and stopped the Preview with `INCOMPLETE_PREFIX`).
//! The same holds for the three Previews run as one sweep.
//!
//! The values of a role do not depend on the period (docs/spec/dsl.md §5: a prefix
//! function's value depends only on `start` and the prefix after it), so a sub-period's
//! role and qualification cells are the full period's cells of its days; its quantities
//! (cash, holdings) are not, since it starts with the initial cash.

mod common;

use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::path::Path;

use common::*;
use qrp_data::{DataPlane, Date, View};
use qrp_dsl::ParamValue;
use qrp_dsl::derived::{Item, Options, update};
use qrp_strategy::{
    DayEvent, Definition, PreviewError, PreviewSet, Progress, Strategy, Summary, Threshold,
    preview, preview_sets,
};
use serde_json::Value;

/// The daily batch's options: a fixed moment and a disk with room.
const NOW: Options = Options {
    now: 1_800_000_000,
    free_bytes: u64::MAX,
    min_free_bytes: 0,
};

/// 40 instruments over 18 months: rows from the first session, late listings that come
/// first in the view's instrument order, missing rows (an `INCOMPLETE_PREFIX` from there
/// on), and 2:1 splits (the RSI reads `adj_close`). Every third day is up and every third
/// day down, so that the Wilder means of gains and losses are never 0.
fn world() -> World {
    let mut w = World::new("2024-06-25", "2025-12-31");
    let n = w.sessions.len();
    let mut seed: u64 = 12345;
    let mut order: Vec<usize> = (0..40).collect();
    order.sort_by_key(|i| (i * 17) % 40);
    for i in order {
        let code = format!("{}0", 1301 + i);
        let mut close = 1000.0 + 50.0 * i as f64;
        let first = if i % 7 == 3 { 200 - i * 3 } else { 0 };
        let mut scale = 1.0;
        for k in 0..n {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let r = ((seed >> 33) as f64 / (1u64 << 31) as f64) - 0.5;
            let wave = ((k as f64) / (5.0 + i as f64 * 0.7)).sin();
            close *= 1.0
                + match k % 3 {
                    0 => 0.01 + 0.01 * r.abs(),
                    1 => -0.01 - 0.01 * r.abs(),
                    _ => 0.02 * r + 0.02 * wave,
                };
            if k < first || (i % 5 == 2 && k % 37 == 20 && k < 200) {
                continue;
            }
            let split = i % 6 == 1 && k == 150;
            if split {
                scale *= 0.5;
            }
            let c = (close * scale).round();
            let open = (c * (1.0 + 0.003 * r)).round();
            w.row(
                &code,
                k,
                open,
                c,
                Some(1000.0),
                Some(if split { 0.5 } else { 1.0 }),
            );
        }
        w.classify(&code);
    }
    w
}

/// Wilder's RSI of `adj_close` from `start` (gains and losses as `(|d| ± d) / 2`).
fn rsi(start: Date) -> String {
    let start = format!("start=\"{start}T00:00:00+00:00\"");
    let d = "difference(s.adj_close)";
    format!(
        "(100 - 100 / (1 + wilder_mean((abs({d}) + {d}) / 2, $Day, {start}) \
         / wilder_mean((abs({d}) - {d}) / 2, $Day, {start})))"
    )
}

fn rsi_strategy(day: i64, start: Date) -> Definition {
    let rsi = rsi(start);
    Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: format!("$Day:{day}\n{IMPORT}"),
        filter: None,
        entry: format!("linear_score({rsi},30,70)"),
        exit: format!("{rsi} > 70"),
        exit1: None,
        entry_threshold: Threshold::Value(0.4),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    }
}

/// The area's per-cell files by name: per (instrument, session) its cell's bytes.
type Cells = BTreeMap<String, BTreeMap<(String, String), Vec<u8>>>;

fn cells(area: &Path) -> Cells {
    let meta: Value =
        serde_json::from_slice(&std::fs::read(area.join("area.json")).unwrap()).unwrap();
    let names = |key: &str| -> Vec<String> {
        meta[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect()
    };
    let (instruments, sessions) = (names("instruments"), names("sessions"));
    let blocks: Vec<usize> = meta["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b.as_u64().unwrap() as usize)
        .collect();
    let mut out = Cells::new();
    for name in [
        "entry.values",
        "entry.reasons",
        "exit.values",
        "exit.reasons",
        "qualification.bin",
    ] {
        let bytes = std::fs::read(area.join(name)).unwrap();
        let width = if name.ends_with(".values") { 8 } else { 1 };
        assert_eq!(bytes.len(), instruments.len() * sessions.len() * width);
        let file = out.entry(name.to_owned()).or_default();
        for (b, &start) in blocks.iter().enumerate() {
            let end = blocks.get(b + 1).copied().unwrap_or(sessions.len());
            for (lane, instrument) in instruments.iter().enumerate() {
                let first = instruments.len() * start + lane * (end - start);
                for (k, session) in sessions[start..end].iter().enumerate() {
                    let at = (first + k) * width;
                    file.insert(
                        (instrument.clone(), session.clone()),
                        bytes[at..at + width].to_vec(),
                    );
                }
            }
        }
    }
    out
}

type Days = Vec<(usize, Option<String>, usize)>;

fn day_of(event: &DayEvent<'_>) -> (usize, Option<String>, usize) {
    (
        event.day_index,
        event.equity.map(|e| format!("{:?}", e.equity)),
        event.fills.len(),
    )
}

/// One Preview's result, day events and cells (`None` when it did not complete).
type Outcome = (Result<Summary, PreviewError>, Days, Option<Cells>);

/// The Preview of `$Day` = `day` over `from..=to`, run as the batch job of a scheduler
/// with `lanes` rooms when `lanes` > 1 (so that its work may take free lanes).
fn run_preview(view: &View, start: Date, day: i64, from: Date, to: Date, lanes: usize) -> Outcome {
    if lanes > 1 {
        use qrp_data::schedule::{Priority, Scheduler, Weight};
        let scheduler = Scheduler::new(lanes);
        let job = scheduler.submit(Priority::Batch, Weight::Heavy);
        return job
            .run(|_| run_preview(view, start, day, from, to, 1))
            .unwrap();
    }
    let area = tempfile::tempdir().unwrap();
    let mut days = Vec::new();
    let result = preview(
        view,
        &rsi_strategy(day, start),
        &[("Day", ParamValue::Int(day))],
        &request(from, to, "1000000"),
        area.path(),
        |event| {
            days.push(day_of(&event));
            ControlFlow::Continue(())
        },
    );
    let cells = result.is_ok().then(|| cells(area.path()));
    (result, days, cells)
}

#[derive(Default)]
struct Record {
    days: BTreeMap<usize, Days>,
    results: BTreeMap<usize, Result<Summary, PreviewError>>,
}

impl Progress for Record {
    fn day(&mut self, set: usize, event: DayEvent<'_>) -> ControlFlow<()> {
        self.days.entry(set).or_default().push(day_of(&event));
        ControlFlow::Continue(())
    }

    fn done(&mut self, set: usize, result: &Result<Summary, PreviewError>) {
        self.results.insert(set, result.clone());
    }
}

/// The Previews of every `$Day` of [`DAYS`] over `from..=to` as one sweep (one plan; the
/// sets after the first run ahead on free lanes), as [`run_preview`] runs them.
fn run_sweep(view: &View, start: Date, from: Date, to: Date, lanes: usize) -> Vec<Outcome> {
    if lanes > 1 {
        use qrp_data::schedule::{Priority, Scheduler, Weight};
        let scheduler = Scheduler::new(lanes);
        let job = scheduler.submit(Priority::Batch, Weight::Heavy);
        return job.run(|_| run_sweep(view, start, from, to, 1)).unwrap();
    }
    let root = tempfile::tempdir().unwrap();
    let definitions: Vec<Definition> = DAYS.iter().map(|d| rsi_strategy(*d, start)).collect();
    let parameters: Vec<[(&str, ParamValue); 1]> = DAYS
        .iter()
        .map(|d| [("Day", ParamValue::Int(*d))])
        .collect();
    let areas: Vec<_> = (0..DAYS.len())
        .map(|k| root.path().join(k.to_string()))
        .collect();
    let sets: Vec<PreviewSet<'_>> = (0..DAYS.len())
        .map(|k| PreviewSet {
            definition: &definitions[k],
            parameters: &parameters[k],
            area: &areas[k],
        })
        .collect();
    let mut record = Record::default();
    preview_sets(view, &sets, &request(from, to, "1000000"), &mut record);
    (0..DAYS.len())
        .map(|k| {
            let result = record.results.remove(&k).unwrap();
            let cells = result.is_ok().then(|| cells(&areas[k]));
            (result, record.days.remove(&k).unwrap_or_default(), cells)
        })
        .collect()
}

/// The view with a window budget of `months` calendar months (`None`: one window) and the
/// derived store or not.
fn open(root: &Path, months: Option<usize>, derived: bool) -> View {
    let mut view = DataPlane::new(root).open_view().unwrap();
    let per_month = view.instrument_ids().count() * 23 * qrp_data::WINDOW_BYTES_PER_CELL;
    view.set_window_bytes(months.map_or(usize::MAX / 2, |m| m * per_month));
    if !derived {
        view.set_derived_root(None);
    }
    view
}

const DAYS: [i64; 3] = [5, 14, 20];

#[test]
fn mid_history_previews_with_a_held_prefix_exit_are_those_of_one_window() {
    let w = world();
    let s = w.sessions.clone();
    let last = s[s.len() - 1];
    let (root, _) = w.open();
    // The Data Plane laid out by calendar month, as `qrp relayout-data-plane` leaves it.
    DataPlane::new(root.path()).relayout().unwrap();
    let start = s[1];
    // The periods start in the middle of the Data Plane: 5 months and 1 month before its
    // end; with 7-month windows each is one block, while the grid from `start` is split
    // at December 2025.
    let froms = [day("2025-07-24"), day("2025-11-04")];

    let whole = open(root.path(), None, false);
    let mut expected = BTreeMap::new();
    for from in froms {
        for d in DAYS {
            expected.insert((from, d), run_preview(&whole, start, d, from, last, 1));
        }
    }
    // The case of the regression: Previews that complete, holding instruments whose Exit
    // (the RSI's prefix) is read every day they are held, and sells by it.
    for outcome in expected.values() {
        let summary = outcome.0.as_ref().unwrap();
        assert!(summary.counts.fills > 0, "{summary:?}");
    }
    assert!(
        expected
            .values()
            .all(|o| o.0.as_ref().unwrap().open_positions > 0
                || o.0.as_ref().unwrap().decisions.sells.signals > 0)
    );
    assert!(
        expected
            .values()
            .filter(|o| o.0.as_ref().unwrap().decisions.sells.signals > 0)
            .count()
            >= 4
    );

    // The derived store holds the three Strategies with their declared `$Day`, as
    // `qrp build-derived-store` stores the saved Strategies.
    let definitions: Vec<Definition> = DAYS.iter().map(|d| rsi_strategy(*d, start)).collect();
    let strategies: Vec<Strategy> = definitions
        .iter()
        .map(|d| Strategy::compile(d, &[]).unwrap())
        .collect();
    let items: Vec<Item<'_>> = strategies
        .iter()
        .enumerate()
        .map(|(k, strategy)| Item {
            name: k.to_string(),
            programs: vec![&strategy.entry, &strategy.exit],
        })
        .collect();
    let report = update(&open(root.path(), None, true), &items, &NOW).unwrap();
    assert!(
        report.items.iter().all(|i| i.outcome == "BUILT"),
        "{report:?}"
    );

    for months in [None, Some(1), Some(7)] {
        for derived in [false, true] {
            let view = open(root.path(), months, derived);
            if derived {
                // The evaluation resumes from a stored month's state before the period (after
                // 2025-06-30), from the day before it: `difference` reads one observation
                // before, and no instrument misses that day.
                let request = qrp_dsl::Request {
                    from: froms[0],
                    to: last,
                    targets: qrp_dsl::Targets::Instruments(
                        view.instrument_ids().map(str::to_owned).collect(),
                    ),
                    primary_admission: false,
                };
                let evaluation =
                    qrp_dsl::evaluate(&strategies[1].exit, &view, &request, |_| {}).unwrap();
                assert_eq!(evaluation.resumed_after, Some(day("2025-06-27")));
            }
            for lanes in [1, 4] {
                for from in froms {
                    let swept = run_sweep(&view, start, from, last, lanes);
                    for (d, outcome) in DAYS.iter().zip(&swept) {
                        assert!(
                            *outcome == expected[&(from, *d)],
                            "sweep, months {months:?}, derived {derived}, lanes {lanes}, \
                             from {from}, $Day {d}: {:?}",
                            outcome.0
                        );
                    }
                    for d in DAYS {
                        let outcome = run_preview(&view, start, d, from, last, lanes);
                        assert!(
                            outcome == expected[&(from, d)],
                            "months {months:?}, derived {derived}, lanes {lanes}, from {from}, \
                             $Day {d}: {:?}",
                            outcome.0
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_sub_period_has_the_role_and_qualification_cells_of_the_whole_period() {
    let w = world();
    let s = w.sessions.clone();
    let last = s[s.len() - 1];
    let (root, _) = w.open();
    let start = s[1];
    // An Exit that is known on every day (it sells when the RSI is unknown), so that the
    // whole period completes whatever it holds.
    let rsi = rsi(start);
    let definition = |d: i64| Definition {
        exit_signal: None,
        exit_threshold: None,
        exit: format!("!is_known({rsi})"),
        ..rsi_strategy(d, start)
    };
    let run = |view: &View, d: i64, from: Date| -> Cells {
        let area = tempfile::tempdir().unwrap();
        let result = preview(
            view,
            &definition(d),
            &[("Day", ParamValue::Int(d))],
            &request(from, last, "1000000"),
            area.path(),
            |_| ControlFlow::Continue(()),
        );
        assert!(result.is_ok(), "{result:?}");
        cells(area.path())
    };
    for months in [None, Some(1), Some(7)] {
        for derived in [false, true] {
            let view = open(root.path(), months, derived);
            for d in DAYS {
                let full = run(&view, d, s[0]);
                for from in [day("2025-07-24"), day("2025-11-04"), s[200]] {
                    for (name, cells) in run(&view, d, from) {
                        assert!(!cells.is_empty());
                        for (key, cell) in cells {
                            assert_eq!(
                                Some(&cell),
                                full[&name].get(&key),
                                "months {months:?}, derived {derived}, $Day {d}, from {from}: \
                                 {name} {key:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}
