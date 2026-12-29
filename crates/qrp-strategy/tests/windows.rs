//! A Preview read window by window (docs/spec/data.md, dsl.md): whatever the window budget,
//! a Preview and a sweep give the same results, day events and area contents as one window
//! over the whole period. Only the order of the per-cell files' blocks follows the windows
//! (`area.json` `blocks`); their cells are compared lane by lane.

mod common;

use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::path::Path;

use common::*;
use qrp_data::View;
use qrp_dsl::ParamValue;
use qrp_strategy::{
    DayEvent, Definition, PreviewError, PreviewSet, Progress, Summary, Threshold, preview,
    preview_sets,
};
use serde_json::Value;

const CODES: [&str; 5] = ["13010", "13020", "13030", "13040", "13050"];

/// Nine months of five instruments, with a split, a few days without a row, and an
/// instrument that becomes qualified only in the third month.
fn world() -> World {
    let mut w = World::new("2024-01-01", "2024-09-30");
    let n = w.sessions.len();
    for (i, code) in CODES.iter().enumerate() {
        let mut scale = 1.0;
        for k in 0..n {
            if i == 3 && k % 23 == 11 {
                continue;
            }
            let close = 100.0 + ((k * 7 + i * 13) % 19) as f64;
            // A 2:1 split of the second instrument on the first session of April.
            let split = i == 1 && w.sessions[k] == day("2024-04-01");
            if split {
                scale = 0.5;
            }
            let factor = if split { 0.5 } else { 1.0 };
            w.row(
                code,
                k,
                (close - 0.5) * scale,
                close * scale,
                Some(1000.0),
                Some(factor),
            );
        }
        for k in 0..n {
            if i == 4 && w.sessions[k] < day("2024-03-01") {
                continue;
            }
            w.master(code, k);
        }
    }
    w
}

/// Every file of an area by name, with the per-cell files' cells in lane order (each
/// lane's days together, as one block over the whole period gives them) and `area.json`
/// without its `blocks`.
fn contents(area: &Path) -> BTreeMap<String, Value> {
    let meta: Value =
        serde_json::from_slice(&std::fs::read(area.join("area.json")).unwrap()).unwrap();
    let lanes = meta["instruments"].as_array().unwrap().len();
    let days = meta["sessions"].as_array().unwrap().len();
    let blocks: Vec<usize> = meta["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b.as_u64().unwrap() as usize)
        .collect();
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir(area).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let bytes = std::fs::read(&path).unwrap();
        let width = if name.ends_with(".values") {
            8
        } else if name.ends_with(".reasons") || name == "qualification.bin" {
            1
        } else if name == "area.json" {
            let mut meta = meta.clone();
            meta.as_object_mut().unwrap().remove("blocks");
            out.insert(name, meta);
            continue;
        } else {
            out.insert(name, Value::from(bytes));
            continue;
        };
        assert_eq!(bytes.len(), lanes * days * width, "{name}");
        let mut cells = Vec::with_capacity(bytes.len());
        for lane in 0..lanes {
            for (b, &start) in blocks.iter().enumerate() {
                let end = blocks.get(b + 1).copied().unwrap_or(days);
                let at = (lanes * start + lane * (end - start)) * width;
                cells.extend_from_slice(&bytes[at..at + (end - start) * width]);
            }
        }
        out.insert(name, Value::from(cells));
    }
    out
}

/// The window budget of `months` calendar months for this world (`None`: one window).
fn with_budget(view: &mut View, months: Option<usize>) {
    let per_month = CODES.len() * 23 * qrp_data::WINDOW_BYTES_PER_CELL;
    view.set_window_bytes(months.map_or(usize::MAX / 2, |m| m * per_month));
}

type Days = Vec<(usize, Option<String>, usize)>;

fn day_of(event: &DayEvent<'_>) -> (usize, Option<String>, usize) {
    (
        event.day_index,
        event.equity.map(|e| format!("{:?}", e.equity)),
        event.fills.len(),
    )
}

#[derive(Default)]
struct Record {
    days: BTreeMap<usize, Days>,
    results: BTreeMap<usize, Result<Summary, PreviewError>>,
}

impl Progress for Record {
    fn start(&mut self, _: usize) -> ControlFlow<()> {
        ControlFlow::Continue(())
    }

    fn day(&mut self, set: usize, event: DayEvent<'_>) -> ControlFlow<()> {
        self.days.entry(set).or_default().push(day_of(&event));
        ControlFlow::Continue(())
    }

    fn done(&mut self, set: usize, result: &Result<Summary, PreviewError>) {
        self.results.insert(set, result.clone());
    }
}

/// One Preview: its result, day events and area contents.
type Outcome = (
    Result<Summary, PreviewError>,
    Days,
    Option<BTreeMap<String, Value>>,
);

fn alone(view: &View, definition: &Definition, from: usize, to: usize) -> Outcome {
    let s = &world().sessions;
    let area = tempfile::tempdir().unwrap();
    let mut days = Vec::new();
    let result = preview(
        view,
        definition,
        &[],
        &request(s[from], s[to], "100000"),
        area.path(),
        |event| {
            days.push(day_of(&event));
            ControlFlow::Continue(())
        },
    );
    let files = result.is_ok().then(|| contents(area.path()));
    (result, days, files)
}

fn sweep(view: &View, sets: &[(Definition, Vec<(&str, ParamValue)>)], from: usize) -> Vec<Outcome> {
    let s = &world().sessions;
    let root = tempfile::tempdir().unwrap();
    let areas: Vec<_> = (0..sets.len())
        .map(|k| root.path().join(k.to_string()))
        .collect();
    let batch: Vec<PreviewSet<'_>> = sets
        .iter()
        .zip(&areas)
        .map(|((definition, parameters), area)| PreviewSet {
            definition,
            parameters,
            area,
        })
        .collect();
    let mut record = Record::default();
    preview_sets(
        view,
        &batch,
        &request(s[from], s[s.len() - 1], "100000"),
        &mut record,
    );
    (0..sets.len())
        .map(|k| {
            let result = record.results.remove(&k).unwrap();
            let files = result.is_ok().then(|| contents(&areas[k]));
            (result, record.days.remove(&k).unwrap_or_default(), files)
        })
        .collect()
}

#[test]
fn every_window_budget_gives_the_preview_of_one_window() {
    let w = world();
    let s = w.sessions.clone();
    let n = s.len();
    let (_root, mut view) = w.open();
    let start = format!("start=\"{}T00:00:00+00:00\"", s[0]);
    let plain = definition(
        "linear_score(pct_change(s.adj_close,3),-0.05,0.05)",
        "pct_change(s.close,1) < -0.04",
        0.6,
    );
    let swept = Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: format!("$n:2\n$th:0.5\n{IMPORT}"),
        filter: Some("rolling_mean(s.close,5) > 103".into()),
        entry: format!(
            "linear_score(rolling_mean(100*wilder_mean(s.close,$n,{start}),3),10000,11500)"
        ),
        exit: "lag(s.close,2) > s.close * 1.06".into(),
        exit1: None,
        entry_threshold: Threshold::Parameter("th".into()),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    };
    // An Exit that cannot be computed on some days of a held instrument (dividing by zero at
    // a close of 110; a missing day is skipped): the holding is kept and the day recorded.
    let unknown_exit = definition(
        "linear_score(s.close,100,118)",
        "difference(s.close,1) < -100 | 1 / (s.close - 110) < -100",
        0.3,
    );
    let set = |n: i64, th: f64| vec![("n", ParamValue::Int(n)), ("th", ParamValue::Number(th))];
    let sets = vec![
        (swept.clone(), set(2, 0.5)),
        (swept.clone(), set(4, 0.3)),
        (plain.clone(), vec![]),
    ];

    with_budget(&mut view, None);
    let periods = [(5, n - 1), (40, 150), (n - 12, n - 1)];
    let whole: Vec<Outcome> = periods
        .iter()
        .flat_map(|&(from, to)| {
            [
                alone(&view, &plain, from, to),
                alone(&view, &unknown_exit, from, to),
            ]
        })
        .collect();
    let whole_sweep = sweep(&view, &sets, 10);
    assert!(
        whole
            .iter()
            .any(|o| o.0.is_ok() && o.1.iter().any(|d| d.2 > 0))
    );
    assert!(
        whole
            .iter()
            .any(|o| o.0.as_ref().is_ok_and(|s| !s.unknown_cells.is_empty())),
        "a Preview that keeps a holding whose Exit is unknown"
    );
    assert!(whole_sweep.iter().all(|o| o.0.is_ok()));

    for months in [1, 2, 4] {
        with_budget(&mut view, Some(months));
        let windowed: Vec<Outcome> = periods
            .iter()
            .flat_map(|&(from, to)| {
                [
                    alone(&view, &plain, from, to),
                    alone(&view, &unknown_exit, from, to),
                ]
            })
            .collect();
        assert_eq!(windowed, whole, "{months}-month windows");
        assert_eq!(
            sweep(&view, &sets, 10),
            whole_sweep,
            "{months}-month windows, sweep"
        );
    }
}
