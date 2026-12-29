//! Strategy Previews and sweeps with the derived store (docs/spec/data.md §4.8): the area's
//! files (byte for byte, `area.json` included), the day events and the results are those
//! of the same Preview without it, also for a Preview of the last day only, which resumes
//! from the stored states of the day before it.

mod common;

use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::path::Path;

use common::*;
use qrp_data::{DataPlane, Date, View};
use qrp_dsl::derived::{Item, Options, update};
use qrp_dsl::{ParamValue, Request, Targets, evaluate};
use qrp_strategy::{
    DayEvent, Definition, PreviewError, PreviewSet, Progress, Strategy, Summary, Threshold, judge,
    preview, preview_sets,
};

/// The daily batch's options: a fixed moment and a disk with room.
const NOW: Options = Options {
    now: 1_800_000_000,
    free_bytes: u64::MAX,
    min_free_bytes: 0,
};

const CODES: [&str; 4] = ["13010", "13020", "13030", "13040"];

fn world() -> World {
    world_until(usize::MAX)
}

/// The daily row of instrument `i` on session `k` (none on the days it has no row): open,
/// close and factor.
fn row_of(sessions: &[Date], i: usize, k: usize) -> Option<(f64, f64, f64)> {
    if i == 3 && k % 23 == 11 {
        return None;
    }
    let close = 100.0 + ((k * 7 + i * 13) % 19) as f64;
    let split = day("2024-04-01");
    let scale = if i == 1 && sessions[k] >= split {
        0.5
    } else {
        1.0
    };
    let factor = if i == 1 && sessions[k] == split {
        0.5
    } else {
        1.0
    };
    Some(((close - 0.5) * scale, close * scale, factor))
}

/// The calendar and master rows through 2024-09-30, and daily rows of the sessions before
/// `until`.
fn world_until(until: usize) -> World {
    let mut w = World::new("2024-01-01", "2024-09-30");
    let sessions = w.sessions.clone();
    let n = sessions.len().min(until);
    for (i, code) in CODES.iter().enumerate() {
        for k in 0..n {
            if let Some((open, close, factor)) = row_of(&sessions, i, k) {
                w.row(code, k, open, close, Some(1000.0), Some(factor));
            }
        }
        w.classify(code);
    }
    w
}

/// Every file of an area, byte for byte.
fn files(area: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(area)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read(&path).unwrap())
        })
        .collect()
}

type Days = Vec<(usize, Option<String>, usize)>;

fn day_of(event: &DayEvent<'_>) -> (usize, Option<String>, usize) {
    (
        event.day_index,
        event.equity.map(|e| format!("{:?}", e.equity)),
        event.fills.len(),
    )
}

type Outcome = (
    Result<Summary, PreviewError>,
    Days,
    Option<BTreeMap<String, Vec<u8>>>,
);

fn alone(
    view: &View,
    definition: &Definition,
    parameters: &[(&str, ParamValue)],
    from: Date,
    to: Date,
) -> Outcome {
    let area = tempfile::tempdir().unwrap();
    let mut days = Vec::new();
    let result = preview(
        view,
        definition,
        parameters,
        &request(from, to, "100000"),
        area.path(),
        |event| {
            days.push(day_of(&event));
            ControlFlow::Continue(())
        },
    );
    let files = result.is_ok().then(|| files(area.path()));
    (result, days, files)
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

fn sweep(
    view: &View,
    sets: &[(Definition, Vec<(&str, ParamValue)>)],
    from: Date,
    to: Date,
) -> Vec<Outcome> {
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
    preview_sets(view, &batch, &request(from, to, "100000"), &mut record);
    (0..sets.len())
        .map(|k| {
            let result = record.results.remove(&k).unwrap();
            let files = result.is_ok().then(|| files(&areas[k]));
            (result, record.days.remove(&k).unwrap_or_default(), files)
        })
        .collect()
}

/// The calendar index of the latest first session of a month at or before index `t`.
fn month_before(s: &[Date], t: usize) -> usize {
    (1..=t)
        .rev()
        .find(|&i| s[i].month() != s[i - 1].month())
        .unwrap()
}

#[test]
fn previews_and_sweeps_with_the_store_are_those_without_it() {
    let w = world();
    let s = w.sessions.clone();
    let n = s.len();
    let (root, view) = w.open();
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
    let set = |n: i64, th: f64| vec![("n", ParamValue::Int(n)), ("th", ParamValue::Number(th))];
    let sets = vec![
        (swept.clone(), set(2, 0.5)),
        (swept.clone(), set(4, 0.3)),
        (plain.clone(), vec![]),
    ];
    // The store holds the saved definitions as the daily batch stores them: declared
    // parameter values (so `$n` = 4 is not stored, and that set computes every day).
    let compiled: Vec<Strategy> = [&swept, &plain]
        .iter()
        .map(|d| Strategy::compile(d, &[]).unwrap())
        .collect();
    let items: Vec<Item<'_>> = compiled
        .iter()
        .enumerate()
        .map(|(k, strategy)| Item {
            name: k.to_string(),
            programs: strategy
                .filter
                .iter()
                .chain([&strategy.entry, &strategy.exit])
                .collect(),
        })
        .collect();
    let report = update(&view, &items, &NOW).unwrap();
    // The second definition has history functions only: nothing to store.
    let outcomes: Vec<&str> = report.items.iter().map(|i| i.outcome.as_str()).collect();
    assert_eq!(outcomes, ["BUILT", "NO_STATE"], "{report:?}");
    // The last day alone starts from the `wilder_mean` states at the latest month's first
    // session from which `rolling_mean(…, 3)` reads its window again.
    let entry = &compiled[0].entry;
    let request = Request {
        from: s[n - 1],
        to: s[n - 1],
        targets: Targets::Instruments(CODES.iter().map(|c| format!("JP_{}", &c[..4])).collect()),
        primary_admission: true,
    };
    let evaluation = evaluate(entry, &view, &request, |_| {}).unwrap();
    assert_eq!(
        evaluation.resumed_after,
        Some(s[month_before(&s, n - 3) - 1])
    );

    let mut without = DataPlane::new(root.path()).open_view().unwrap();
    without.set_derived_root(None);
    let periods = [
        (s[n - 1], s[n - 1]),
        (s[n - 2], s[n - 1]),
        (s[n - 12], s[n - 1]),
        (s[40], s[150]),
        (s[5], s[n - 1]),
    ];
    for (from, to) in periods {
        for (definition, parameters) in &sets {
            let with = alone(&view, definition, parameters, from, to);
            assert!(with.0.is_ok(), "{from}..{to}: {:?}", with.0);
            let expected = alone(&without, definition, parameters, from, to);
            assert_eq!(with, expected, "{from}..{to}");
        }
        assert_eq!(
            sweep(&view, &sets, from, to),
            sweep(&without, &sets, from, to),
            "{from}..{to}, sweep"
        );
    }
}

/// The daily batch's result for the last day is the backtest's: after the batch stored the
/// states through the day before and then extended them by the appended day, today's
/// judgement (the Preview of the last day, resuming from the stored states) has the role
/// values and qualifications of the last day of a Preview of the whole period computed
/// without the store, bit for bit, and its Exits are that day's.
#[test]
fn the_daily_batch_judges_the_last_day_as_the_backtest_does() {
    let n = World::new("2024-01-01", "2024-09-30").sessions.len();
    let w = world_until(n - 1);
    let s = w.sessions.clone();
    let (root, view) = w.open();
    let start = format!("start=\"{}T00:00:00+00:00\"", s[0]);
    let definitions = [
        Definition {
            chart_reads: Vec::new(),
            exit_held: None,
            selection: None,
            exit_signal: None,
            exit_threshold: None,
            declarations: format!("$n:3\n$th:0.5\n{IMPORT}"),
            filter: Some("rolling_mean(s.close,5) > 103".into()),
            entry: format!(
                "linear_score(rolling_mean(100*wilder_mean(s.close,$n,{start}),3),10000,11500)"
            ),
            exit: "lag(s.close,2) > s.close * 1.06".into(),
            exit1: None,
            entry_threshold: Threshold::Parameter("th".into()),
            exit1_ratio: None,
            exit_more_ratios: Vec::new(),
        },
        definition(
            "linear_score(pct_change(s.adj_close,3),-0.05,0.05)",
            "pct_change(s.close,1) < -0.04",
            0.6,
        ),
    ];
    let compiled: Vec<Strategy> = definitions
        .iter()
        .map(|d| Strategy::compile(d, &[]).unwrap())
        .collect();
    let items: Vec<Item<'_>> = compiled
        .iter()
        .enumerate()
        .map(|(k, strategy)| Item {
            name: k.to_string(),
            programs: strategy
                .filter
                .iter()
                .chain([&strategy.entry, &strategy.exit])
                .collect(),
        })
        .collect();
    let report = update(&view, &items, &NOW).unwrap();
    // The second definition has history functions only: nothing to store.
    let outcomes: Vec<&str> = report.items.iter().map(|i| i.outcome.as_str()).collect();
    assert_eq!(outcomes, ["BUILT", "NO_STATE"], "{report:?}");
    // The daily fetch appends the last day; the batch extends the states by it.
    let rows: Vec<serde_json::Value> = CODES
        .iter()
        .enumerate()
        .filter_map(|(i, code)| {
            let (open, close, factor) = row_of(&s, i, n - 1)?;
            Some(serde_json::json!({
                "Date": s[n - 1].to_string(), "Code": code,
                "O": open, "H": open.max(close), "L": open.min(close), "C": close,
                "Vo": 1000.0, "AdjFactor": factor,
            }))
        })
        .collect();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_daily_bars(serde_json::json!({ "data": rows }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    let report = update(&view, &items, &NOW).unwrap();
    assert_eq!(report.items[0].outcome, "EXTENDED", "{report:?}");
    assert_eq!(report.items[1].outcome, "NO_STATE", "{report:?}");
    // From the `wilder_mean` states at the latest month's first session from which
    // `rolling_mean(…, 3)` reads its window, or the filter's `rolling_mean(…, 5)` window.
    let first = month_before(&s, n - 3).min(n - 5);
    assert_eq!(report.items[0].resumed_after, Some(s[first - 1]));
    let last_day = Request {
        from: s[n - 1],
        to: s[n - 1],
        targets: Targets::Instruments(CODES.iter().map(|c| format!("JP_{}", &c[..4])).collect()),
        primary_admission: true,
    };
    let evaluation = evaluate(&compiled[0].entry, &view, &last_day, |_| {}).unwrap();
    assert_eq!(
        evaluation.resumed_after,
        Some(s[month_before(&s, n - 3) - 1]),
        "the judgement resumes"
    );
    let mut without = plane.open_view().unwrap();
    without.set_derived_root(None);
    let settings = qrp_dsl::Settings {
        target_gross_budget_jpy: 10_000_000,
        minimum_purchasable_lots: 1,
    };
    // Per instrument: the qualifications and the role values, bit for bit.
    let values = |rows: Vec<qrp_strategy::DecisionRow>| -> BTreeMap<String, String> {
        rows.into_iter()
            .map(|r| {
                let bits = |v: &qrp_strategy::RoleValue| (v.value.map(f64::to_bits), v.reason);
                let key = r.instrument_id.clone();
                let filter = r.filter.as_ref().map(bits);
                let text = format!(
                    "{} {} {:?} {:?} {:?}",
                    r.qualification,
                    r.order_qualification,
                    filter,
                    bits(&r.entry),
                    bits(&r.exit)
                );
                (key, text)
            })
            .collect()
    };
    for definition in &definitions {
        let area = tempfile::tempdir().unwrap();
        let judged = judge(&view, definition, &[], settings, None, area.path()).unwrap();
        assert_eq!(judged.day, s[n - 1]);
        let today = values(
            qrp_strategy::PreviewArea::open(area.path())
                .unwrap()
                .last_day_decisions()
                .unwrap(),
        );
        // The backtest binds the declared values the judgement used.
        let parameters: Vec<(&str, ParamValue)> = judged
            .parameters
            .iter()
            .map(|(name, value)| (name.as_str(), *value))
            .collect();
        let backtest = tempfile::tempdir().unwrap();
        preview(
            &without,
            definition,
            &parameters,
            &request(s[5], s[n - 1], "100000"),
            backtest.path(),
            |_| ControlFlow::Continue(()),
        )
        .unwrap();
        let rows = qrp_strategy::PreviewArea::open(backtest.path())
            .unwrap()
            .last_day_decisions()
            .unwrap();
        let exits: Vec<String> = rows
            .iter()
            .filter(|r| r.exit.value.is_some_and(|v| v != 0.0))
            .map(|r| r.instrument_id.clone())
            .collect();
        assert_eq!(today, values(rows));
        assert_eq!(judged.exits, exits);
        assert!(!today.is_empty());
    }
}

/// The judgement of the last day from the stored states, for the Strategies a generator makes
/// (a Filter and an Exit of typed expressions beside an Entry of `wilder_mean`): the decisions
/// of the day, bit for bit, are those of the backtest to that day without the store (the
/// judgement and the daily batch of strategy.md §6 for any expression, not the few above).
/// A refusal is the same refusal both ways, and neither way panics.
///
/// `JUDGE_SEED` (default 1) and `JUDGE_N` (default 40) set what is made.
#[test]
fn generated_judgements_from_the_stored_states_are_the_backtests_last_day() {
    use common::exprgen::{Reads, Rng, cond, set_price_scale};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let env = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let (seed, count) = (env("JUDGE_SEED", 1), env("JUDGE_N", 40) as usize);
    set_price_scale(10.0);
    let mut r = Rng::new(seed);
    let market = Reads {
        position: false,
        snapshot: false,
        track: false,
    };
    let n = World::new("2024-01-01", "2024-09-30").sessions.len();
    let w = world_until(n - 1);
    let s = w.sessions.clone();
    let (root, view) = w.open();
    let start = format!("start=\"{}T00:00:00+00:00\"", s[0]);
    let definitions: Vec<Definition> = (0..count)
        .map(|_| Definition {
            chart_reads: Vec::new(),
            exit_held: None,
            selection: None,
            exit_signal: None,
            exit_threshold: None,
            declarations: format!("$n:3\n$th:0.5\n{IMPORT}"),
            filter: r.chance(2).then(|| cond(&mut r, 3, market).render()),
            entry: format!(
                "linear_score(rolling_mean(100*wilder_mean(s.close,$n,{start}),3),10000,11500)"
            ),
            exit: cond(&mut r, 3, market).render(),
            exit1: None,
            entry_threshold: Threshold::Parameter("th".into()),
            exit1_ratio: None,
            exit_more_ratios: Vec::new(),
        })
        .collect();
    // What the checker accepts is what is run.
    let compiled: Vec<Option<Strategy>> = definitions
        .iter()
        .map(|d| Strategy::compile(d, &[]).ok())
        .collect();
    let items: Vec<Item<'_>> = compiled
        .iter()
        .enumerate()
        .filter_map(|(k, strategy)| {
            let strategy = strategy.as_ref()?;
            Some(Item {
                name: k.to_string(),
                programs: strategy
                    .filter
                    .iter()
                    .chain([&strategy.entry, &strategy.exit])
                    .collect(),
            })
        })
        .collect();
    update(&view, &items, &NOW).unwrap();
    // The daily fetch appends the last day; the batch extends the states by it.
    let rows: Vec<serde_json::Value> = CODES
        .iter()
        .enumerate()
        .filter_map(|(i, code)| {
            let (open, close, factor) = row_of(&s, i, n - 1)?;
            Some(serde_json::json!({
                "Date": s[n - 1].to_string(), "Code": code,
                "O": open, "H": open.max(close), "L": open.min(close), "C": close,
                "Vo": 1000.0, "AdjFactor": factor,
            }))
        })
        .collect();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_daily_bars(serde_json::json!({ "data": rows }).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    let view = plane.open_view().unwrap();
    let report = update(&view, &items, &NOW).unwrap();
    let extended = report
        .items
        .iter()
        .filter(|i| i.outcome == "EXTENDED")
        .count();
    let mut without = plane.open_view().unwrap();
    without.set_derived_root(None);
    let settings = qrp_dsl::Settings {
        target_gross_budget_jpy: 10_000_000,
        minimum_purchasable_lots: 1,
    };
    let values = |rows: Vec<qrp_strategy::DecisionRow>| -> BTreeMap<String, String> {
        rows.into_iter()
            .map(|r| {
                let bits = |v: &qrp_strategy::RoleValue| (v.value.map(f64::to_bits), v.reason);
                let key = r.instrument_id.clone();
                let filter = r.filter.as_ref().map(bits);
                let text = format!(
                    "{} {} {:?} {:?} {:?}",
                    r.qualification,
                    r.order_qualification,
                    filter,
                    bits(&r.entry),
                    bits(&r.exit)
                );
                (key, text)
            })
            .collect()
    };
    std::panic::set_hook(Box::new(|_| {}));
    let (mut compared, mut refused) = (0, 0);
    let mut failures = Vec::new();
    for (k, definition) in definitions.iter().enumerate() {
        let label = format!(
            "#{k}: filter {:?} exit {}",
            definition.filter, definition.exit
        );
        if compiled[k].is_none() {
            refused += 1;
            continue;
        }
        let ran = catch_unwind(AssertUnwindSafe(|| {
            let area = tempfile::tempdir().unwrap();
            let judged = judge(&view, definition, &[], settings, None, area.path());
            let today = judged.as_ref().ok().map(|_| {
                values(
                    qrp_strategy::PreviewArea::open(area.path())
                        .unwrap()
                        .last_day_decisions()
                        .unwrap(),
                )
            });
            let parameters: Vec<(&str, ParamValue)> = judged
                .as_ref()
                .map(|j| {
                    j.parameters
                        .iter()
                        .map(|(name, value)| (name.as_str(), *value))
                        .collect()
                })
                .unwrap_or_default();
            let backtest = tempfile::tempdir().unwrap();
            let ran = preview(
                &without,
                definition,
                &parameters,
                &request(s[5], s[n - 1], "100000"),
                backtest.path(),
                |_| ControlFlow::Continue(()),
            );
            let rows = ran.as_ref().ok().map(|_| {
                qrp_strategy::PreviewArea::open(backtest.path())
                    .unwrap()
                    .last_day_decisions()
                    .unwrap()
            });
            (
                judged.map(|j| j.exits).map_err(|e| e.code),
                today,
                ran.map(|_| ()).map_err(|e| e.code),
                rows,
            )
        }));
        match ran {
            Err(payload) => {
                let what = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_default();
                failures.push(format!("a way panics: {what}\n  {label}"));
            }
            Ok((judged, today, ran, rows)) => match (judged, ran) {
                (Err(a), Err(b)) => {
                    refused += 1;
                    if a != b {
                        failures.push(format!("refusals differ: {a} {b}\n  {label}"));
                    }
                }
                (Ok(exits), Ok(())) => {
                    compared += 1;
                    let rows = rows.unwrap();
                    // The backtest holds what it bought on the days before (its rows of the
                    // last day include the positions); the judgement holds nothing.
                    let held: Vec<String> = rows
                        .iter()
                        .filter(|r| r.held)
                        .map(|r| r.instrument_id.clone())
                        .collect();
                    let rows: Vec<_> = rows.into_iter().filter(|r| !r.held).collect();
                    let exits: Vec<String> =
                        exits.into_iter().filter(|id| !held.contains(id)).collect();
                    let backtest_exits: Vec<String> = rows
                        .iter()
                        .filter(|r| r.exit.value.is_some_and(|v| v != 0.0))
                        .map(|r| r.instrument_id.clone())
                        .collect();

                    let today = today.map(|t| {
                        t.into_iter()
                            .filter(|(id, _)| !held.contains(id))
                            .collect::<BTreeMap<_, _>>()
                    });
                    let backtest_values = values(rows);
                    if today.as_ref() != Some(&backtest_values) || exits != backtest_exits {
                        let mut why = String::new();
                        if let Some(today) = &today {
                            for (id, text) in today {
                                if backtest_values.get(id) != Some(text) {
                                    why.push_str(&format!(
                                        "\n    {id}: judgement {text} | backtest {:?}",
                                        backtest_values.get(id)
                                    ));
                                }
                            }
                        }
                        failures.push(format!(
                            "the judgement of the stored states is not the backtest's last day (exits {exits:?} {backtest_exits:?}){why}\n  {label}"
                        ));
                    }
                }
                (a, b) => failures.push(format!(
                    "one way refuses: judgement {:?}, backtest {:?}\n  {label}",
                    a.map(|_| ()),
                    b
                )),
            },
        }
    }
    let _ = std::panic::take_hook();
    println!(
        "JUDGE|seed={seed} n={count} compared={compared} refused={refused} extended_states={extended} failures={}",
        failures.len()
    );
    assert!(
        failures.is_empty(),
        "JUDGE_SEED={seed} JUDGE_N={count}\n{}",
        failures.join("\n")
    );
}
