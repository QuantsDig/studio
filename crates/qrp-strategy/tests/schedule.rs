//! Previews and sweeps as jobs of a scheduler (docs/spec/runtime.md §3): a live judgement
//! queued while a sweep runs takes the room at the sweep's next safe point (between the
//! sets, at a day of the day loop), the sweep goes on after it with the same results, day
//! events and area files as when it runs alone, and a sweep cancelled while it is paused
//! stops at its next day. Today's judgement is the Preview of the last day's decisions,
//! with the derived store as without it.

mod common;

use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use common::*;
use qrp_data::schedule::{Canceller, Priority, Scheduler, Weight};
use qrp_data::{DataPlane, View};
use qrp_dsl::derived::{Item, Options, update};
use qrp_dsl::{ParamValue, Settings};
use qrp_strategy::{
    DayEvent, Definition, Judgement, PreviewError, PreviewSet, Progress, Strategy, Summary,
    Threshold, judge, preview_sets,
};

/// The daily batch's options: a fixed moment and a disk with room.
const NOW: Options = Options {
    now: 1_800_000_000,
    free_bytes: u64::MAX,
    min_free_bytes: 0,
};

const CODES: [&str; 5] = ["13010", "13020", "13030", "13040", "13050"];

fn world() -> World {
    let mut w = World::new("2024-01-01", "2024-06-28");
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

fn strategy(start: &str) -> Definition {
    Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: format!("$n:2\n$th:0.5\n{IMPORT}"),
        filter: Some("s.close > 101".into()),
        entry: format!(
            "linear_score(rolling_mean(100*wilder_mean(s.close,$n,start=\"{start}T00:00:00+00:00\"),3),10000,11500)"
        ),
        exit: "pct_change(s.close,1) < -0.05".into(),
        exit1: None,
        entry_threshold: Threshold::Parameter("th".into()),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    }
}

fn settings() -> Settings {
    Settings {
        target_gross_budget_jpy: 10_000_000,
        minimum_purchasable_lots: 1,
    }
}

type Days = BTreeMap<usize, Vec<(usize, Option<String>, usize)>>;

/// What a sweep reported, and its area files.
#[derive(PartialEq, Debug)]
struct Swept {
    results: Vec<Result<Summary, PreviewError>>,
    days: Days,
    files: Vec<Option<BTreeMap<String, Vec<u8>>>>,
}

/// A live judgement submitted from another thread at one of the sweep's progress points.
struct Live {
    thread: JoinHandle<Judgement>,
    done: Arc<AtomicBool>,
}

/// Records the sweep, and at chosen progress points queues a live judgement and checks
/// that it ran before the sweep's next progress point.
struct Driver<'a> {
    root: &'a Path,
    definition: &'a Definition,
    scheduler: Arc<Scheduler>,
    days: Days,
    /// (set, day index) at which a live job is queued; `usize::MAX` days: at the set's end.
    queue_at: Vec<(usize, usize)>,
    live: Option<Live>,
    judged: Vec<Judgement>,
    /// Cancels the sweep at (set, day index), once a live job has paused it there.
    cancel_at: Option<((usize, usize), Canceller)>,
    cancelled: Arc<AtomicBool>,
}

impl Driver<'_> {
    /// Queues a live judgement on another thread and waits until it waits for the room.
    /// With `cancel`, the live job first cancels the sweep (paused for it meanwhile).
    fn queue_live(&mut self, cancel: Option<Canceller>) {
        let done = Arc::new(AtomicBool::new(false));
        let ticket = self.scheduler.submit(Priority::Live, Weight::Light);
        let (root, definition) = (self.root.to_owned(), self.definition.clone());
        let flag = Arc::clone(&done);
        let (scheduler, cancelled) = (Arc::clone(&self.scheduler), Arc::clone(&self.cancelled));
        let thread = std::thread::spawn(move || {
            ticket
                .run(|_| {
                    if let Some(cancel) = cancel {
                        assert_eq!(scheduler.snapshot().paused, 1, "the sweep is paused");
                        cancel.cancel();
                        cancelled.store(true, Ordering::Release);
                    }
                    let view = DataPlane::new(&root).open_view().unwrap();
                    let area = tempfile::tempdir().unwrap();
                    let judged =
                        judge(&view, &definition, &[], settings(), None, area.path()).unwrap();
                    flag.store(true, Ordering::Release);
                    judged
                })
                .unwrap()
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.scheduler.snapshot().waiting == 0 && !done.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        self.live = Some(Live { thread, done });
    }

    /// The live job queued at the previous progress point ran before this one.
    fn check_live(&mut self) {
        if let Some(live) = self.live.take() {
            // With room for one job only, the sweep paused for it.
            if self.scheduler.limit() == 1 {
                assert!(
                    live.done.load(Ordering::Acquire),
                    "the live job runs at the safe point"
                );
            }
            self.judged.push(live.thread.join().unwrap());
        }
    }
}

impl Progress for Driver<'_> {
    fn start(&mut self, _: usize) -> ControlFlow<()> {
        self.check_live();
        if self.cancelled.load(Ordering::Acquire) {
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    }

    fn day(&mut self, set: usize, event: DayEvent<'_>) -> ControlFlow<()> {
        self.check_live();
        if self.cancelled.load(Ordering::Acquire) {
            return ControlFlow::Break(());
        }
        self.days.entry(set).or_default().push((
            event.day_index,
            event.equity.map(|e| format!("{:?}", e.equity)),
            event.fills.len(),
        ));
        if let Some((at, canceller)) = &self.cancel_at
            && *at == (set, event.day_index)
        {
            let canceller = canceller.clone();
            self.queue_live(Some(canceller));
        } else if self.queue_at.contains(&(set, event.day_index)) {
            self.queue_live(None);
        }
        ControlFlow::Continue(())
    }

    fn done(&mut self, set: usize, _: &Result<Summary, PreviewError>) {
        if self.queue_at.contains(&(set, usize::MAX)) {
            self.queue_live(None);
        }
    }
}

struct Run {
    swept: Swept,
    judged: Vec<Judgement>,
    paused: Duration,
}

/// Runs the sweep of `sets` (as a batch job of `scheduler` when given) with live jobs
/// queued at `queue_at`, and the sweep cancelled at `cancel_at`.
fn sweep(
    root: &Path,
    sets: &[(Definition, Vec<(&str, ParamValue)>)],
    scheduler: Option<Arc<Scheduler>>,
    queue_at: Vec<(usize, usize)>,
    cancel_at: Option<(usize, usize)>,
) -> Run {
    let view = DataPlane::new(root).open_view().unwrap();
    let s = sessions(&view);
    let areas_root = tempfile::tempdir().unwrap();
    let areas: Vec<PathBuf> = (0..sets.len())
        .map(|k| areas_root.path().join(k.to_string()))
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
    let request = request(s[3], s[s.len() - 1], "100000");
    let scheduler = scheduler.unwrap_or_else(|| Scheduler::new(1));
    let ticket = scheduler.submit(Priority::Batch, Weight::Heavy);
    let mut driver = Driver {
        root,
        definition: &sets[0].0,
        scheduler: Arc::clone(&scheduler),
        days: Days::new(),
        queue_at,
        live: None,
        judged: Vec::new(),
        cancel_at: cancel_at.map(|at| (at, ticket.canceller())),
        cancelled: Arc::new(AtomicBool::new(false)),
    };
    let paused = Arc::new(Mutex::new(Duration::ZERO));
    let results = ticket
        .run(|ticket| {
            let results = preview_sets(&view, &batch, &request, &mut driver);
            *paused.lock().unwrap() = ticket.paused();
            results
        })
        .unwrap();
    driver.check_live();
    let files = results
        .iter()
        .zip(&areas)
        .map(|(r, area)| r.is_ok().then(|| files(area)))
        .collect();
    let paused = *paused.lock().unwrap();
    Run {
        swept: Swept {
            results,
            days: driver.days,
            files,
        },
        judged: driver.judged,
        paused,
    }
}

fn sessions(view: &View) -> Vec<qrp_data::Date> {
    let mut out = Vec::new();
    for chunk in view.calendar(qrp_data::Date(i32::MIN), qrp_data::Date(i32::MAX)) {
        let columns = qrp_data::CalendarColumns::new(&chunk);
        for (d, division) in columns.session_dates.iter().zip(columns.division) {
            if *division == 1 {
                out.push(qrp_data::Date(*d));
            }
        }
    }
    out
}

#[test]
fn a_sweep_paused_for_live_judgements_gives_the_results_it_gives_alone() {
    let w = world();
    let first = w.sessions[0].to_string();
    let (root, _view) = w.open();
    let definition = strategy(&first);
    let set = |n: i64, th: f64| vec![("n", ParamValue::Int(n)), ("th", ParamValue::Number(th))];
    let sets = vec![
        (definition.clone(), set(2, 0.5)),
        (definition.clone(), set(3, 0.4)),
        (definition.clone(), set(5, 0.5)),
    ];
    let alone = sweep(root.path(), &sets, None, Vec::new(), None);
    assert!(alone.swept.results.iter().all(Result::is_ok));
    assert_eq!(alone.paused, Duration::ZERO);

    // With room for one job: live jobs queued between the sets (after set 0) and inside
    // day loops (sets 1 and 2) run at the very next safe point, ahead of the sweep.
    let preempted = sweep(
        root.path(),
        &sets,
        Some(Scheduler::new(1)),
        vec![(0, usize::MAX), (1, 1), (1, 40), (2, 7)],
        None,
    );
    assert_eq!(preempted.judged.len(), 4);
    assert!(preempted.paused > Duration::ZERO);
    assert_eq!(preempted.swept, alone.swept);

    // Each judgement is the one made with nothing else running.
    let view = DataPlane::new(root.path()).open_view().unwrap();
    let area = tempfile::tempdir().unwrap();
    let quiet = judge(&view, &definition, &[], settings(), None, area.path()).unwrap();
    for judged in &preempted.judged {
        assert_eq!(judged, &quiet);
    }

    // With a room the sweep leaves free (its 3 sets take at most 3 rooms: its own and two
    // lanes) the live job runs beside the sweep (no pause).
    let beside = sweep(
        root.path(),
        &sets,
        Some(Scheduler::new(4)),
        vec![(1, 1)],
        None,
    );
    assert_eq!(beside.paused, Duration::ZERO);
    assert_eq!(beside.swept, alone.swept);

    // When the sweep's lanes hold every room, a lane gives its room to the live job at its
    // next safe point; the results are the same.
    let lent = sweep(
        root.path(),
        &sets,
        Some(Scheduler::new(3)),
        vec![(1, 1), (2, 7)],
        None,
    );
    assert_eq!(lent.judged.len(), 2);
    assert_eq!(lent.swept, alone.swept);
}

#[test]
fn a_sweep_cancelled_while_paused_stops_at_its_next_day() {
    let w = world();
    let first = w.sessions[0].to_string();
    let (root, _view) = w.open();
    let definition = strategy(&first);
    let set = |n: i64| vec![("n", ParamValue::Int(n)), ("th", ParamValue::Number(0.5))];
    let sets = vec![(definition.clone(), set(2)), (definition.clone(), set(3))];
    let run = sweep(
        root.path(),
        &sets,
        Some(Scheduler::new(1)),
        Vec::new(),
        Some((0, 10)),
    );
    assert_eq!(run.judged.len(), 1, "the live job ran first");
    let codes: Vec<&str> = run
        .swept
        .results
        .iter()
        .map(|r| r.as_ref().err().map_or("OK", |e| e.code))
        .collect();
    assert_eq!(
        codes,
        ["STRATEGY_PREVIEW_CANCELLED", "STRATEGY_PREVIEW_CANCELLED"]
    );
    // The set stopped at the day after the one it was paused at.
    assert_eq!(run.swept.days[&0].last().unwrap().0, 10);
}

/// Today's judgement is the last day's decisions of the Preview of that day, the same with
/// the derived store as without it.
#[test]
fn todays_judgement_is_the_last_days_preview_decisions() {
    let w = world();
    let first = w.sessions[0].to_string();
    let (root, _view) = w.open();
    let definition = strategy(&first);
    let mut view = DataPlane::new(root.path()).open_view().unwrap();
    view.set_derived_root(None);
    let area = tempfile::tempdir().unwrap();
    let without = judge(&view, &definition, &[], settings(), None, area.path()).unwrap();
    let s = sessions(&view);
    assert_eq!(without.day, s[s.len() - 1]);
    assert_eq!(
        without.parameters,
        [
            ("n".to_owned(), ParamValue::Int(2)),
            ("th".to_owned(), ParamValue::Number(0.5))
        ]
    );
    assert_eq!(without.entry_threshold, 0.5);
    assert_eq!(
        without.outcomes.values().sum::<usize>(),
        CODES.len(),
        "{without:?}"
    );
    assert!(!without.candidates.is_empty(), "{without:?}");
    for pair in without.candidates.windows(2) {
        assert!(pair[0].entry.value >= pair[1].entry.value);
    }
    for row in &without.candidates {
        assert!(row.entry.value.unwrap() >= 0.5);
    }

    // The same decisions as the Preview of that day.
    let preview_area = tempfile::tempdir().unwrap();
    qrp_strategy::preview(
        &view,
        &definition,
        &[("n", ParamValue::Int(2)), ("th", ParamValue::Number(0.5))],
        &qrp_strategy::PreviewRequest {
            holding: Default::default(),
            from: without.day,
            to: without.day,
            initial_cash: qrp_engine::Decimal::from(10_000_000),
            costs: qrp_engine::Costs {
                commission_rate: 0.0,
                slippage_bps: 0.0,
                withholding_tax: false,
            },
            settings: settings(),
            sizing: qrp_strategy::providers::TACHIBANA,
            provider: qrp_strategy::providers::Provider::Rate,
            record_volume: false,
        },
        preview_area.path(),
        |_| ControlFlow::Continue(()),
    )
    .unwrap();
    let rows = qrp_strategy::PreviewArea::open(preview_area.path())
        .unwrap()
        .last_day_decisions()
        .unwrap();
    let candidates: Vec<&str> = rows
        .iter()
        .filter(|r| matches!(r.outcome, "CANDIDATE" | "INSUFFICIENT_CURRENT_CASH"))
        .map(|r| r.instrument_id.as_str())
        .collect();
    let mut judged: Vec<&str> = without
        .candidates
        .iter()
        .map(|r| r.instrument_id.as_str())
        .collect();
    judged.sort_unstable();
    assert_eq!(judged, candidates);

    // An override of a parameter is used.
    let other = judge(
        &view,
        &definition,
        &[("th", ParamValue::Number(0.0))],
        settings(),
        None,
        tempfile::tempdir().unwrap().path(),
    )
    .unwrap();
    assert_eq!(other.entry_threshold, 0.0);
    assert!(other.candidates.len() >= without.candidates.len());

    // With the derived store, as the daily batch builds it for the saved Strategy.
    let view = DataPlane::new(root.path()).open_view().unwrap();
    let compiled = Strategy::compile(&definition, &[]).unwrap();
    let items = [Item {
        name: "s1/1".into(),
        programs: compiled
            .filter
            .iter()
            .chain([&compiled.entry, &compiled.exit])
            .collect(),
    }];
    let report = update(&view, &items, &NOW).unwrap();
    assert_eq!(report.items[0].outcome, "BUILT", "{report:?}");
    let view = DataPlane::new(root.path()).open_view().unwrap();
    let with = judge(
        &view,
        &definition,
        &[],
        settings(),
        None,
        tempfile::tempdir().unwrap().path(),
    )
    .unwrap();
    assert_eq!(with, without);
}
