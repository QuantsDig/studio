//! The column day loop (the days decided from facts built per group of days, ahead on
//! spare lanes) gives what deciding every cell one by one gives: the same results, day
//! events and area files, alone and in a sweep whose sets share their Exit, on one thread
//! and with lanes, over several windows, and when the run is cancelled on a day.
//!
//! One test: the cell-by-cell switch ([`decide_cell_by_cell`]) holds for the whole process.

mod common;

use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::path::Path;

use common::*;
use qrp_data::View;
use qrp_data::schedule::{Priority, Scheduler, Weight};
use qrp_dsl::ParamValue;
use qrp_strategy::{
    DayEvent, Definition, PreviewError, PreviewSet, Progress, Summary, Threshold,
    decide_cell_by_cell, preview_sets,
};

const CODES: [&str; 6] = ["13010", "13020", "13030", "13040", "13050", "13060"];

/// Nine months of six instruments: a split, days without a row (some while held: the day
/// itself is PRICE_ROW_MISSING, and the next day's Exit skips it), an instrument qualified
/// only from March, and prices at which the cash buys some candidates' lots and not others.
fn world() -> World {
    let mut w = World::new("2024-01-01", "2024-09-30");
    let n = w.sessions.len();
    for (i, code) in CODES.iter().enumerate() {
        let mut scale = 1.0;
        for k in 0..n {
            if i == 4 && k % 23 == 11 && w.sessions[k] < day("2024-03-01") {
                continue;
            }
            // Days without a row from March on, some while held.
            if i < 4 && k % 17 == 5 + i && w.sessions[k] >= day("2024-03-01") {
                continue;
            }
            let close = 100.0 * (1 + i % 3) as f64 + ((k * 7 + i * 13) % 19) as f64;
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
    // Delisting notices: two instruments, decided while the Strategy may hold them (the
    // holding is sold, the instrument not bought any more), and one decided before the
    // run's first day.
    w.delisting_decided("1301", day("2024-05-10"), day("2024-07-15"));
    w.delisting_decided("1302", day("2024-06-20"), day("2024-08-01"));
    w.delisting_listed("1304", day("2024-04-15"));
    w.delisting_decided("1303", day("2024-03-12"), day("2024-04-30"));
    w.delisting_decided("1305", day("2024-04-09"), day("2024-06-28"));
    w.delisting_decided("1306", day("2024-05-21"), day("2024-09-27"));
    w
}

fn strategy(filter: Option<&str>) -> Definition {
    with_exit(filter, "pct_change(s.close,1) < -0.04")
}

fn with_exit(filter: Option<&str>, exit: &str) -> Definition {
    qrp_strategy::script::split_held(&Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: format!("$n:2\n$th:0.4\n{IMPORT}"),
        filter: filter.map(str::to_owned),
        entry: "linear_score(rolling_mean(pct_change(s.close,1),$n),-0.1,0.1)".into(),
        exit: exit.into(),
        exit1: None,
        entry_threshold: Threshold::Parameter("th".into()),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    })
}

fn files(area: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(area)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (
                e.file_name().into_string().unwrap(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

/// A set: its definition and parameters.
type Set<'a> = (Definition, Vec<(&'a str, ParamValue)>);

/// What a run reported: per set its result, day events and (when it succeeded) area files.
type Outcome = Vec<(
    Result<Summary, PreviewError>,
    Vec<(usize, Option<String>, usize)>,
    Option<BTreeMap<String, Vec<u8>>>,
)>;

#[derive(Default)]
struct Record {
    days: BTreeMap<usize, Vec<(usize, Option<String>, usize)>>,
    results: BTreeMap<usize, Result<Summary, PreviewError>>,
    /// The (set, day index) at which the run is cancelled.
    cancel_at: Option<(usize, usize)>,
}

impl Progress for Record {
    fn day(&mut self, set: usize, event: DayEvent<'_>) -> ControlFlow<()> {
        self.days.entry(set).or_default().push((
            event.day_index,
            event.equity.map(|e| format!("{:?}", e.equity)),
            event.fills.len(),
        ));
        if self.cancel_at == Some((set, event.day_index)) {
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    }

    fn done(&mut self, set: usize, result: &Result<Summary, PreviewError>) {
        self.results.insert(set, result.clone());
    }
}

/// Runs `sets` as one sweep from session `from` (as a batch job of a scheduler with
/// `rooms` rooms when given, whose spare rooms are lanes).
fn run(
    view: &View,
    sets: &[Set<'_>],
    slots: Option<u32>,
    from: usize,
    rooms: Option<usize>,
    cancel_at: Option<(usize, usize)>,
) -> Outcome {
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
    let mut request = request(s[from], s[s.len() - 1], "100000");
    request.holding.max_positions = slots;
    let mut record = Record {
        cancel_at,
        ..Record::default()
    };
    match rooms {
        None => {
            preview_sets(view, &batch, &request, &mut record);
        }
        Some(rooms) => {
            let scheduler = Scheduler::new(rooms);
            let ticket = scheduler.submit(Priority::Batch, Weight::Heavy);
            ticket
                .run(|_| preview_sets(view, &batch, &request, &mut record))
                .unwrap();
        }
    }
    (0..sets.len())
        .map(|k| {
            let result = record.results.remove(&k).unwrap();
            let files = result.is_ok().then(|| files(&areas[k]));
            (result, record.days.remove(&k).unwrap_or_default(), files)
        })
        .collect()
}

/// The run with the column day loop, checked against the run deciding cell by cell.
fn same_as_cell_by_cell(
    view: &View,
    sets: &[Set<'_>],
    slots: Option<u32>,
    from: usize,
    rooms: Option<usize>,
    cancel_at: Option<(usize, usize)>,
) -> Outcome {
    decide_cell_by_cell(true);
    let cells = run(view, sets, slots, from, rooms, cancel_at);
    decide_cell_by_cell(false);
    let columns = run(view, sets, slots, from, rooms, cancel_at);
    assert_eq!(
        columns, cells,
        "sets {sets:?} slots {slots:?} from {from} rooms {rooms:?}"
    );
    columns
}

#[test]
fn the_column_day_loop_decides_as_cell_by_cell() {
    let (_root, mut view) = world().open();
    let set = |n: i64, th: f64| vec![("n", ParamValue::Int(n)), ("th", ParamValue::Number(th))];
    let plain = strategy(None);
    let filtered = strategy(Some("s.close > 105"));
    // A Filter and an Exit that cannot be computed on some days (dividing by zero at a
    // close of 105 and of 210): those instruments are skipped on those days.
    let failing = with_exit(
        Some("1 / (s.close - 105) > -1"),
        "pct_change(s.close,1) < -0.04 | 1 / (s.close - 210) < -1",
    );
    // A Selection after the Entry (strategy.md §4.3), alone and with a Filter; and one that
    // cannot be computed on some days (dividing by zero at a close of 105).
    let selected = Definition {
        selection: Some("s.close > 105".into()),
        ..strategy(None)
    };
    let both = Definition {
        selection: Some("s.close < 215".into()),
        ..strategy(Some("s.close > 105"))
    };
    let selection_failing = Definition {
        selection: Some("1 / (s.close - 105) > -1".into()),
        ..strategy(None)
    };
    // An Exit and an exit1 that read the held position, with a snapshot: computed for the
    // held instruments in the day loop.
    let positional = qrp_strategy::script::split_held(&Definition {
        exit_signal: None,
        exit_threshold: None,
        declarations: format!("$n:2\n$th:0.4\n{IMPORT}\nsnapshot stop = s.close * 0.97"),
        exit: "s.close < position.snap.stop | position.bars_held >= 12 | pct_change(s.close,1) < -0.04"
            .into(),
        exit1: Some("s.close >= position.entry_price * 1.03 | s.close >= position.high_since_entry".into()),
        ..strategy(None)
    });
    // Alone, a set with and without a Filter; then three sets sharing their Exit (the facts
    // of the Exit built once per window) with different Entries and thresholds. A case has the
    // holding limit of its run: at most two holdings (three, for the last) and the cash split
    // over the day's BUYs; the BUYs beyond the free slots are not submitted.
    let cases: Vec<(Option<u32>, Vec<Set<'_>>)> = vec![
        (None, vec![(plain.clone(), set(2, 0.4))]),
        (None, vec![(filtered.clone(), set(3, 0.3))]),
        (
            None,
            vec![
                (plain.clone(), set(2, 0.4)),
                (plain.clone(), set(5, 0.2)),
                (filtered.clone(), set(2, 0.5)),
            ],
        ),
        (None, vec![(failing.clone(), set(2, 0.4))]),
        (
            None,
            vec![
                (failing.clone(), set(2, 0.4)),
                (failing.clone(), set(3, 0.3)),
            ],
        ),
        (None, vec![(positional.clone(), set(2, 0.4))]),
        // Sets whose Exits read the held position share the Exit file of known false cells
        // (and so the facts), next to a set without.
        (
            None,
            vec![
                (positional.clone(), set(2, 0.4)),
                (positional.clone(), set(3, 0.3)),
                (plain.clone(), set(2, 0.4)),
            ],
        ),
        (None, vec![(selected.clone(), set(2, 0.4))]),
        (None, vec![(both.clone(), set(3, 0.3))]),
        (None, vec![(selection_failing.clone(), set(2, 0.4))]),
        // Sets sharing their Exit with and without a Selection.
        (
            None,
            vec![
                (selected.clone(), set(2, 0.4)),
                (plain.clone(), set(2, 0.4)),
                (both.clone(), set(2, 0.5)),
            ],
        ),
        (Some(2), vec![(plain.clone(), set(2, 0.4))]),
        (
            Some(3),
            vec![
                (positional.clone(), set(2, 0.4)),
                (plain.clone(), set(3, 0.3)),
                (plain.clone(), set(2, 0.4)),
            ],
        ),
    ];
    // One window, and windows of two months (several blocks, each of several groups).
    for months in [None, Some(2)] {
        let per_month = CODES.len() * 23 * qrp_data::WINDOW_BYTES_PER_CELL;
        view.set_window_bytes(months.map_or(usize::MAX / 2, |m| m * per_month));
        for (slots, sets) in &cases {
            let slots = *slots;
            let alone = same_as_cell_by_cell(&view, sets, slots, 6, None, None);
            for (result, days, _) in &alone {
                let summary = result.as_ref().unwrap();
                assert!(summary.counts.fills > 0, "the run trades");
                assert!(days.len() > 100);
            }
            // Holdings on a day without a row are kept as PRICE_ROW_MISSING, the same way in
            // both day loops (the next day's Exit skips that day and is known).
            assert!(alone.iter().any(|(result, _, _)| {
                result
                    .as_ref()
                    .unwrap()
                    .decisions
                    .outcomes
                    .get("PRICE_ROW_MISSING")
                    .is_some_and(|&n| n > 0)
            }));
            // Cells that could not be computed are skipped and recorded, the same way in
            // both day loops.
            if sets[0].0 == failing {
                for (result, _, _) in &alone {
                    let cells = &result.as_ref().unwrap().unknown_cells;
                    for role in ["filter", "exit"] {
                        assert!(
                            cells
                                .iter()
                                .any(|c| c.role == role && c.reason == "ZERO_DENOMINATOR"),
                            "{role}"
                        );
                    }
                }
            }
            // The Selection stops the buys it is not true for, and a cell it could not be
            // computed in is skipped and recorded, the same way in both day loops.
            if sets[0].0 == selected || sets[0].0 == both {
                let outcomes = &alone[0].0.as_ref().unwrap().decisions.outcomes;
                assert!(
                    outcomes
                        .get("SELECTION_NOT_MATCHED")
                        .is_some_and(|&n| n > 0),
                    "{outcomes:?}"
                );
            }
            if sets[0].0 == selection_failing {
                let summary = alone[0].0.as_ref().unwrap();
                assert!(
                    summary
                        .unknown_cells
                        .iter()
                        .any(|c| c.role == "selection" && c.reason == "ZERO_DENOMINATOR")
                );
                assert!(
                    summary
                        .decisions
                        .outcomes
                        .get("SELECTION_INPUT_UNAVAILABLE")
                        .is_some_and(|&n| n > 0)
                );
            }
            // The delisting rule works the same in both day loops (the runs were compared
            // above): the holdings of the notified instruments are sold, and they are not
            // bought once the notice is usable.
            if slots.is_none() && sets[0].0 == plain {
                let summary = alone[0].0.as_ref().unwrap();
                assert!(
                    summary.decisions.outcomes["DELISTING_SELL"] > 0,
                    "{:?}",
                    summary.decisions.outcomes
                );
                assert!(summary.decisions.not_qualified["DELISTING_ANNOUNCED"] > 0);
            }
            if sets[0].0 == positional {
                let summary = alone[0].0.as_ref().unwrap();
                assert!(summary.decisions.outcomes.contains_key("EXIT_STAGE1"));
                assert!(summary.decisions.outcomes.contains_key("EXIT_SELL"));
                // The sells by reason (compared with the cell-by-cell loop's with the
                // summary): more than one of the Exit's operands sells, and the first stage.
                let selling: Vec<&str> = summary
                    .sell_reasons
                    .iter()
                    .filter(|r| r.sells > 0)
                    .map(|r| r.reason.as_str())
                    .collect();
                assert!(
                    selling.len() >= 3 && selling.contains(&"exit1"),
                    "{selling:?}"
                );
            }
            if slots.is_some() {
                let summary = alone[0].0.as_ref().unwrap();
                assert!(
                    summary.decisions.outcomes["POSITION_LIMIT_REACHED"] > 0,
                    "{:?}",
                    summary.decisions.outcomes
                );
            }
            // With lanes: the facts are built ahead on them, and the results are the same.
            for rooms in [2, 4, 8] {
                let laned = same_as_cell_by_cell(&view, sets, slots, 6, Some(rooms), None);
                assert_eq!(laned, alone);
            }
        }
    }
    // Cancelled on a day of the second set: it stops at that day boundary, and the sets
    // after it are cancelled.
    let sets = &cases[2].1;
    for rooms in [None, Some(2), Some(4), Some(8)] {
        let cancelled = same_as_cell_by_cell(&view, sets, None, 6, rooms, Some((1, 70)));
        assert!(cancelled[0].0.is_ok());
        for (result, _, _) in &cancelled[1..] {
            assert_eq!(
                result.as_ref().err().map(|e| e.code),
                Some("STRATEGY_PREVIEW_CANCELLED")
            );
        }
        assert_eq!(cancelled[1].1.last().unwrap().0, 70);
    }
}
