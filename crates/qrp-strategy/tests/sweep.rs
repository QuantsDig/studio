//! A sweep (`preview_sets`): every set's result and area are the ones `preview` gives it
//! alone, what the sets share is written once, and a set refused or a shared evaluation
//! that cannot run does not change the other sets' results.

mod common;

use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use common::*;
use qrp_dsl::ParamValue;
use qrp_strategy::{
    DayEvent, Definition, PreviewError, PreviewSet, Progress, Summary, Threshold, preview,
    preview_sets, with_pass_state_bytes,
};

const CODES: [&str; 5] = ["13010", "13020", "13030", "13040", "13050"];

fn world() -> World {
    let mut w = World::new("2024-06-03", "2024-08-30");
    let n = w.sessions.len();
    for (i, code) in CODES.iter().enumerate() {
        for k in 0..n {
            let close = 100.0 + ((k * 7 + i * 13) % 19) as f64;
            w.bar(code, k, close - 0.5, close);
        }
        w.classify(code);
    }
    w
}

/// Every file of an area by name.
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

fn swept(declarations: &str, entry: &str, exit: &str) -> Definition {
    Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: declarations.to_owned(),
        filter: Some("s.close > 101".into()),
        entry: entry.to_owned(),
        exit: exit.to_owned(),
        exit1: None,
        entry_threshold: Threshold::Parameter("th".into()),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    }
}

#[derive(Default)]
struct Record {
    events: Vec<String>,
    days: BTreeMap<usize, Vec<(usize, Option<f64>, usize)>>,
}

impl Progress for Record {
    fn start(&mut self, set: usize) -> ControlFlow<()> {
        self.events.push(format!("start {set}"));
        ControlFlow::Continue(())
    }

    fn day(&mut self, set: usize, event: DayEvent<'_>) -> ControlFlow<()> {
        self.days.entry(set).or_default().push((
            event.day_index,
            event.equity.map(|e| e.equity),
            event.fills.len(),
        ));
        ControlFlow::Continue(())
    }

    fn done(&mut self, set: usize, result: &Result<Summary, PreviewError>) {
        self.events.push(format!(
            "done {set} {}",
            result.as_ref().err().map_or("OK", |e| e.code)
        ));
    }
}

/// Runs `sets` alone and as one sweep and checks that each set's result, day events and
/// area are the same; returns the sweep's areas and recorded events.
fn compare(
    view: &qrp_data::View,
    sets: &[(Definition, Vec<(&str, ParamValue)>)],
    request: &qrp_strategy::PreviewRequest,
) -> (tempfile::TempDir, Vec<PathBuf>, Record) {
    let alone_root = tempfile::tempdir().unwrap();
    let mut alone = Vec::new();
    for (k, (definition, parameters)) in sets.iter().enumerate() {
        let area = alone_root.path().join(k.to_string());
        let mut days = Vec::new();
        let result = preview(view, definition, parameters, request, &area, |event| {
            days.push((
                event.day_index,
                event.equity.map(|e| e.equity),
                event.fills.len(),
            ));
            ControlFlow::Continue(())
        });
        alone.push((result, days, area));
    }
    let swept_root = tempfile::tempdir().unwrap();
    let areas: Vec<PathBuf> = (0..sets.len())
        .map(|k| swept_root.path().join(k.to_string()))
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
    let results = preview_sets(view, &batch, request, &mut record);
    assert_eq!(results.len(), sets.len());
    for (k, (result, (expected, days, area))) in results.iter().zip(&alone).enumerate() {
        assert_eq!(result, expected, "set {k}");
        if result.is_ok() {
            assert_eq!(record.days.get(&k), Some(days), "set {k}");
            assert_eq!(files(&areas[k]), files(area), "set {k}");
        } else {
            assert!(!record.days.contains_key(&k), "set {k}");
        }
    }
    (swept_root, areas, record)
}

#[test]
fn a_sweep_gives_every_set_its_own_result_and_writes_shared_roles_once() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let start = format!("start=\"{}T00:00:00+00:00\"", s[0]);
    let declarations = format!("$n:2\n$th:0.5\n{IMPORT}");
    let entry =
        format!("linear_score(rolling_mean(100*wilder_mean(s.close,$n,{start}),3),10000,11500)");
    let exit = "pct_change(s.close,1) < -0.05";
    let definition = swept(&declarations, &entry, exit);
    // The same rules under another alias and parameter name.
    let renamed = swept(
        "$k:2\n$th:0.5\nimport primary jquants.equity.daily as t",
        &format!("linear_score(rolling_mean(100*wilder_mean(t.close,$k,{start}),3),10000,11500)"),
        "pct_change(t.close,1) < -0.05",
    )
    .filter(Some("t.close > 101".into()));
    let set = |n: i64, th: f64| vec![("n", ParamValue::Int(n)), ("th", ParamValue::Number(th))];
    let sets = vec![
        (definition.clone(), set(2, 0.5)),
        (definition.clone(), set(3, 0.5)),
        // Refused (a parameter missing): the others still run.
        (definition.clone(), vec![("n", ParamValue::Int(2))]),
        // The same values as the first set: every role is shared.
        (definition.clone(), set(2, 0.5)),
        // The same roles with another threshold.
        (definition.clone(), set(2, 0.2)),
        (
            renamed,
            vec![("k", ParamValue::Int(3)), ("th", ParamValue::Number(0.5))],
        ),
    ];
    let request = request(s[3], s[s.len() - 1], "100000");
    let (_dir, areas, record) = compare(&view, &sets, &request);
    assert_eq!(
        record.events,
        [
            "start 0",
            "done 0 OK",
            "start 1",
            "done 1 OK",
            "done 2 DSL_PARAMETER_BINDING_REQUIRED",
            "start 3",
            "done 3 OK",
            "start 4",
            "done 4 OK",
            "start 5",
            "done 5 OK",
        ]
    );
    // The sets trade, and differently.
    let fills = |k: usize| record.days[&k].iter().map(|d| d.2).sum::<usize>();
    assert!(fills(0) > 0 && fills(1) > 0);
    assert_ne!(record.days[&0], record.days[&1]);
    assert_ne!(record.days[&0], record.days[&4]);
    assert_eq!(record.days[&0], record.days[&3]);
    // Evaluated in passes of one set each (no state fits): each set's result is still its
    // own alone.
    let (_dir_passes, _, passes) = with_pass_state_bytes(0, || compare(&view, &sets, &request));
    assert_eq!(passes.events, record.events);
    assert_eq!(passes.days, record.days);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let links = |k: usize, name: &str| std::fs::metadata(areas[k].join(name)).unwrap().nlink();
        // One Exit for every set (the renamed one too), one Entry per value of $n.
        assert_eq!(links(0, "exit.values"), 5);
        assert_eq!(links(0, "filter.reasons"), 5);
        assert_eq!(links(0, "entry.values"), 3);
        assert_eq!(links(1, "entry.values"), 2);
        assert_eq!(links(5, "entry.values"), 2);
    }
    #[cfg(not(unix))]
    let _ = areas;
}

#[test]
fn a_shared_evaluation_that_cannot_run_runs_every_set_alone() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let declarations = format!("$n:2\n$th:0.5\n{IMPORT}");
    let good = swept(
        &declarations,
        "linear_score(rolling_mean(s.close,$n),100,110)",
        "s.close < 101",
    );
    // A `start` that is not the beginning of a calendar day is refused by the evaluation,
    // not by the checks.
    let noon = swept(
        &declarations,
        "linear_score(wilder_mean(s.close,$n,start=\"2024-06-08T12:00:00+00:00\"),100,110)",
        "s.close < 101",
    );
    let set = |n: i64| vec![("n", ParamValue::Int(n)), ("th", ParamValue::Number(0.5))];
    let sets = vec![(good.clone(), set(2)), (noon, set(2)), (good, set(4))];
    let request = request(s[5], s[s.len() - 1], "100000");
    let (_dir, _areas, record) = compare(&view, &sets, &request);
    assert_eq!(
        record.events,
        [
            "start 0",
            "done 0 OK",
            "start 1",
            "done 1 DSL_INVALID_START",
            "start 2",
            "done 2 OK",
        ]
    );
}

trait WithFilter {
    fn filter(self, filter: Option<String>) -> Self;
}

impl WithFilter for Definition {
    fn filter(mut self, filter: Option<String>) -> Definition {
        self.filter = filter;
        self
    }
}

/// A Progress that records like [`Record`] and stops at day `day_index` of set `set`.
struct Stopping {
    record: Record,
    at: Option<(usize, usize)>,
}

impl Progress for Stopping {
    fn start(&mut self, set: usize) -> ControlFlow<()> {
        self.record.start(set)
    }

    fn day(&mut self, set: usize, event: DayEvent<'_>) -> ControlFlow<()> {
        let index = event.day_index;
        let _ = self.record.day(set, event);
        if self.at == Some((set, index)) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    }

    fn done(&mut self, set: usize, result: &Result<Summary, PreviewError>) {
        self.record.done(set, result);
    }
}

/// A sweep's results, events, and the files of each area of a set that completed.
type Swept = (
    Vec<Result<Summary, PreviewError>>,
    Record,
    Vec<Option<BTreeMap<String, Vec<u8>>>>,
);

/// A sweep run as a job of a scheduler with `rooms` rooms (its later sets' day loops and
/// its evaluation's chunks of lanes then run on the free rooms), or outside any job.
fn sweep_in(
    view: &qrp_data::View,
    sets: &[(Definition, Vec<(&str, ParamValue)>)],
    request: &qrp_strategy::PreviewRequest,
    rooms: Option<usize>,
    at: Option<(usize, usize)>,
) -> Swept {
    use qrp_data::schedule::{Priority, Scheduler, Weight};
    let root = tempfile::tempdir().unwrap();
    let areas: Vec<PathBuf> = (0..sets.len())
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
    let mut progress = Stopping {
        record: Record::default(),
        at,
    };
    let results = match rooms {
        None => preview_sets(view, &batch, request, &mut progress),
        Some(rooms) => Scheduler::new(rooms)
            .submit(Priority::Batch, Weight::Heavy)
            .run(|_| preview_sets(view, &batch, request, &mut progress))
            .unwrap(),
    };
    let files = results
        .iter()
        .zip(&areas)
        .map(|(result, area)| result.is_ok().then(|| files(area)))
        .collect();
    (results, progress.record, files)
}

#[test]
fn sets_and_lanes_on_free_rooms_give_what_one_thread_gives() {
    // Enough instruments for the evaluation to split them into chunks of lanes.
    let mut w = World::new("2024-06-03", "2024-08-30");
    let n = w.sessions.len();
    for i in 0..80 {
        let code = format!("{:04}0", 1301 + i);
        for k in 0..n {
            let close = 100.0 + ((k * 7 + i * 13) % 19) as f64;
            w.bar(&code, k, close - 0.5, close);
        }
        w.classify(&code);
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let start = format!("start=\"{}T00:00:00+00:00\"", s[0]);
    let definition = swept(
        &format!("$n:2\n$th:0.5\n{IMPORT}"),
        &format!("linear_score(rolling_mean(100*wilder_mean(s.close,$n,{start}),3),10000,11500)"),
        "pct_change(s.close,1) < -0.05",
    );
    let set = |n: i64, th: f64| vec![("n", ParamValue::Int(n)), ("th", ParamValue::Number(th))];
    let sets = vec![
        (definition.clone(), set(2, 0.5)),
        (definition.clone(), set(3, 0.5)),
        (definition.clone(), vec![("n", ParamValue::Int(2))]),
        (definition.clone(), set(4, 0.4)),
        (definition.clone(), set(5, 0.3)),
        (definition, set(2, 0.2)),
    ];
    let request = request(s[3], s[s.len() - 1], "100000");
    let alone = sweep_in(&view, &sets, &request, None, None);
    assert!(alone.0.iter().filter(|r| r.is_ok()).count() == 5);
    for rooms in [1, 2, 4, 8] {
        let shared = sweep_in(&view, &sets, &request, Some(rooms), None);
        assert_eq!(shared.0, alone.0, "{rooms} rooms");
        assert_eq!(shared.1.events, alone.1.events, "{rooms} rooms");
        assert_eq!(shared.1.days, alone.1.days, "{rooms} rooms");
        assert_eq!(shared.2, alone.2, "{rooms} rooms");
    }
    // Stopped at a day of a later set, which a free room may have run ahead: the same
    // results and events as on one thread (that set cancelled at that day, the later
    // ones before they start).
    for at in [(3, 5), (1, 1), (5, 40)] {
        let alone = sweep_in(&view, &sets, &request, None, Some(at));
        let shared = sweep_in(&view, &sets, &request, Some(4), Some(at));
        assert_eq!(shared.0, alone.0, "stopped at {at:?}");
        assert_eq!(shared.1.events, alone.1.events, "stopped at {at:?}");
        assert_eq!(shared.1.days, alone.1.days, "stopped at {at:?}");
        assert_eq!(shared.2, alone.2, "stopped at {at:?}");
        assert!(
            alone.0[at.0]
                .as_ref()
                .is_err_and(|e| e.code == "STRATEGY_PREVIEW_CANCELLED")
        );
    }
}

/// Sets of other `markets` in one sweep are other universes: each is the Preview it is alone
/// (a pass never mixes them; the cross-sectional rank counts only the chosen markets).
#[test]
fn sets_of_other_markets_in_one_sweep_are_each_the_preview_alone() {
    let mut w = World::new("2024-06-03", "2024-08-30");
    let n = w.sessions.len();
    for (i, code) in CODES.iter().enumerate() {
        for k in 0..n {
            let close = 100.0 + ((k * 7 + i * 13) % 19) as f64;
            w.bar(code, k, close - 0.5, close);
        }
        // The first three are Prime, the others Growth.
        w.classify_in(code, if i < 3 { "0111" } else { "0113" });
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let set = |markets: &str| {
        let mut d = swept(
            &format!("$th:0.5\n{IMPORT}{markets}"),
            "linear_score(rank(s.close), 0, 1)",
            "pct_change(s.close,1) < -0.05",
        );
        d.filter = None;
        (d, vec![("th", ParamValue::Number(0.5))])
    };
    // Interleaved, so that no two neighbours share a universe.
    let sets = vec![
        set(""),
        set(" markets 111"),
        set(" markets 113"),
        set(" markets 111"),
        set(""),
    ];
    let mut request = request(s[3], s[s.len() - 1], "100000");
    request.holding.max_positions = Some(2);
    let (_dir, _areas, record) = compare(&view, &sets, &request);
    let fills = |k: usize| record.days[&k].iter().map(|d| d.2).sum::<usize>();
    assert!(fills(0) > 0 && fills(1) > 0 && fills(2) > 0);
    assert_ne!(record.days[&1], record.days[&2]);
    assert_eq!(record.days[&1], record.days[&3]);
    assert_eq!(record.days[&0], record.days[&4]);
}
