//! Chains (pointwise and window functions that a lane computes together, without a column per
//! node): every output is bit for bit the one of node-by-node evaluation
//! (`qrp_dsl::without_chains`), whatever the window budget (month windows), the number of
//! lanes (chunks of instruments on free rooms), the missing values and their reasons (rows
//! missing, NULL bars, zero denominators, logarithms of negative numbers, non-finite
//! values), the sweep variants (siblings that feed chains), the cross-sectional functions
//! that break chains, and with the derived store (states written by chains resume as a full
//! recompute, and either evaluation resumes from the other's states).

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use common::*;
use qrp_data::schedule::{Priority, Scheduler, Weight};
use qrp_data::{DataPlane, Date, View};
use qrp_dsl::derived::{Item, Options, update};
use qrp_dsl::{
    Program, Request, Root, Targets, evaluate_many, evaluate_many_unordered, without_chains,
};

/// The daily batch's options: a fixed moment and a disk with room.
const NOW: Options = Options {
    now: 1_800_000_000,
    free_bytes: u64::MAX,
    min_free_bytes: 0,
};

const INSTRUMENTS: usize = 80;

fn codes() -> Vec<String> {
    (0..INSTRUMENTS)
        .map(|i| format!("{:04}0", 1301 + i))
        .collect()
}

fn targets() -> Targets {
    Targets::Instruments(codes().iter().map(|c| format!("JP_{}", &c[..4])).collect())
}

/// Fourteen months of 80 instruments: rows missing now and then, NULL bars, a close of 0
/// (zero denominators), closes far apart (non-finite products), days outside the universe
/// and an unknown sector.
fn world() -> (tempfile::TempDir, View, Vec<Date>) {
    let mut w = World::new("2023-11-01", "2024-12-27");
    let s = w.sessions.clone();
    for (i, code) in codes().iter().enumerate() {
        for (t, d) in s.iter().enumerate() {
            if i % 3 == 1 && (t * (i + 3)) % 29 == 7 {
                continue;
            }
            let base = 100.0 + ((t * 7 + i * 13) % 23) as f64 - (t % 5) as f64 * 0.25;
            let close = match i % 10 {
                // A NULL bar now and then.
                4 if t % 31 == 3 => None,
                // A close of 0 now and then.
                7 if t % 37 == 5 => Some(0.0),
                // Closes so large that a product overflows.
                9 => Some(base * 1e305),
                _ => Some(base + i as f64 * 0.5),
            };
            w.bar(code, *d, close, Some(1000.0 + t as f64), Some(1.0));
            // Some days without a master row (outside the universe), an unknown sector for
            // a stretch.
            if i % 7 == 6 && t % 41 == 9 {
                continue;
            }
            let s33 = if i % 11 == 3 && (100..110).contains(&t) {
                None
            } else if i % 2 == 0 {
                Some("0050")
            } else {
                Some("3700")
            };
            w.master_row(code, *d, s33, "011");
        }
    }
    let (root, view) = w.open();
    (root, view, s)
}

/// The roots evaluated together, each with whether its output is admitted by the universe.
fn sources(start: Date) -> Vec<(String, bool)> {
    let start = format!("start=\"{start}T00:00:00+00:00\"");
    let bar = "input primary c: equity_bar\n";
    let head = "input primary c: equity_bar\ninput s: sector33\n";
    let mut out: Vec<(String, bool)> = Vec::new();
    // The sweep: `wilder_mean` siblings, each feeding a chain of its own.
    for day in [2, 5, 8, 11, 14, 17, 20, 23, 26] {
        out.push((
            format!(
                "{bar}linear_score(rolling_mean(100 * wilder_mean(c.close, {day}, {start}), 3), 30, 70)"
            ),
            true,
        ));
    }
    for (source, admitted) in [
        // Exits (not admitted) and other window chains.
        ("pct_change(c.close, 1) < -0.02", false),
        ("difference(c.close, 3) > 1", false),
        ("lag(c.close, 2) / c.close", true),
        ("pct_change(c.close, 2) * 100", true),
        // Reasons of their own below the top: zero divisors, domain errors, overflow.
        ("rolling_mean(c.close / (c.close - 110), 2) + 1", true),
        (
            "log(pct_change(c.close, 1) + 0.01) + sqrt(pct_change(c.close, 2))",
            true,
        ),
        ("rolling_sum(c.close * 1e306, 3) * 0.5", true),
        ("rolling_sum(c.close * 10, 3)", true),
        ("rolling_sum(c.close * 1e306, 3) > 0", true),
        ("linear_score(c.close * 1e307, 0, 1)", true),
        ("linear_score(c.close / (c.close - 110), 0, 1)", true),
        ("c.close / (c.close * 2 - 220)", true),
        ("pct_change(c.close * 2, 1)", true),
        ("log(pct_change(c.close, 1) + 0.01)", true),
        ("sqrt(pct_change(c.close, 2) * 1)", true),
        // A window whose cells before the first day computed together are another
        // operand's: their reasons of their own must not be read as values.
        (
            "rolling_mean(log(pct_change(c.close, 1) + 0.01), 2) > pct_change(c.close, 1)",
            true,
        ),
        (
            "rolling_sum(sqrt(pct_change(c.close, 1) + 0.005), 3) + pct_change(c.close, 1)",
            true,
        ),
        ("rolling_mean(log(pct_change(c.close, 1) + 0.01), 2)", true),
        (
            "between(c.close, 100, 110) * -abs(clip(c.close - 110, -3, 3))",
            true,
        ),
        (
            "digital_score(c.close, 100, 110) * normal_score(c.close, 105, 4)",
            true,
        ),
        (
            "sign(pct_change(c.close, 1)) * 2 + sign(c.close - 105) * 0.5 + sign(abs(c.close - 100) - 3)",
            true,
        ),
        (
            "is_known(lag(c.close, 1)) & is_finite(pct_change(c.close, 1))",
            true,
        ),
        // Condition × number.
        ("(c.close > 105) * pct_change(c.close, 1)", true),
        (
            "(c.close > 105 & pct_change(c.close, 1) > 0) | c.close < 101",
            true,
        ),
        // Windows of more than 8 cells, nested windows.
        ("rolling_mean(c.close * 2, 12) - lag(c.close, 10)", true),
        (
            "rolling_sum(rolling_mean(difference(c.close, 1), 4), 3)",
            true,
        ),
        // Shared subexpressions and a root read by another root: never inside a chain.
        (
            "rolling_mean(100 * wilder_mean(c.close, 5, START), 3) - c.close",
            true,
        ),
        (
            "rolling_max(100 * wilder_mean(c.close, 5, START), 4) / 100",
            true,
        ),
        ("pct_change(c.close, 1)", true),
        ("rolling_mean(pct_change(c.close, 1), 5) * 2", true),
        // Chains under and over cross-sectional functions, month starts, prefix functions.
        ("rank(pct_change(c.close, 1) * 2) - 0.5", true),
        (
            "top_n(rolling_mean(c.close, 3) - c.close, 5) * c.close",
            true,
        ),
        (
            "pct_change(c.close, 1) - mean(pct_change(c.close, 1) * 1)",
            true,
        ),
        ("c.close / month_start(c.close) - 1", true),
        ("rolling_mean(c.close - month_start(c.close), 4)", true),
        (
            "rolling_corr(c.close, lag(c.close, 1), 5) + rolling_beta(pct_change(c.close, 1), pct_change(c.volume, 1), 4)",
            true,
        ),
        (
            "cumulative_sum(pct_change(c.close, 1) * 100, START) / 10",
            true,
        ),
        ("rolling_mean(c.close - lag(mean(c.close), 1), 3)", true),
    ] {
        out.push((
            format!("{bar}{}", source.replace("START", &start)),
            admitted,
        ));
    }
    out.push((
        format!("{head}rolling_mean(pct_change(c.close, 1) - group_mean(pct_change(c.close, 1), s), 3) * 10"),
        true,
    ));
    out.push((
        format!("{head}group_top_n(c.close, s, 3) * pct_change(c.close, 1)"),
        true,
    ));
    out
}

/// Per root, each lane's cells by (window's first output day, target position).
type Placed = Vec<BTreeMap<(usize, usize), String>>;

fn cells(values: &[f64], reasons: &[Option<qrp_dsl::Reason>]) -> String {
    values
        .iter()
        .zip(reasons)
        .map(|(v, r)| format!("{:x}{r:?}", v.to_bits()))
        .collect::<Vec<_>>()
        .join(",")
}

/// Every root's lanes and the error, from `evaluate_many` (or `evaluate_many_unordered`)
/// run as a job of a scheduler with `rooms` rooms, or outside any job.
fn evaluated(
    programs: &[(Program, bool)],
    view: &View,
    request: &Request,
    rooms: Option<usize>,
    unordered: bool,
) -> (Placed, Vec<usize>) {
    let roots: Vec<Root<'_>> = programs
        .iter()
        .map(|(program, admitted)| Root {
            program,
            primary_admission: *admitted,
        })
        .collect();
    let placed: Mutex<Placed> = Mutex::new(vec![BTreeMap::new(); roots.len()]);
    let run = || {
        let ordered = |k: usize, lane: qrp_dsl::LaneOutput<'_>| {
            let counts = format!("{:?}{:?}", lane.admitted, lane.excluded);
            let cells = cells(lane.values, lane.reasons) + &counts;
            let at = (lane.first_day, lane.position);
            assert!(placed.lock().unwrap()[k].insert(at, cells).is_none());
        };
        if unordered {
            evaluate_many_unordered(
                &roots,
                view,
                request,
                ordered,
                &|k, chunk| {
                    let days = chunk.values.len() / chunk.lanes;
                    let mut placed = placed.lock().unwrap();
                    for l in 0..chunk.lanes {
                        let range = l * days..(l + 1) * days;
                        let cells =
                            cells(&chunk.values[range.clone()], &chunk.reasons[range]) + "NoneNone";
                        let at = (chunk.first_day, chunk.position + l);
                        assert!(placed[k].insert(at, cells).is_none());
                    }
                },
                |_| {},
            )
        } else {
            evaluate_many(&roots, view, request, ordered, |_| {})
        }
        .map(|(_, same_as)| same_as)
        .unwrap_or_else(|e| panic!("{e}"))
    };
    let same_as = match rooms {
        None => run(),
        Some(rooms) => Scheduler::new(rooms)
            .submit(Priority::Batch, Weight::Heavy)
            .run(|_| run())
            .unwrap(),
    };
    (placed.into_inner().unwrap(), same_as)
}

fn compiled(s: &[Date]) -> Vec<(Program, bool)> {
    sources(s[3])
        .into_iter()
        .map(|(source, admitted)| (compile(&source), admitted))
        .collect()
}

fn with_budget(view: &mut View, months: Option<usize>) {
    let per_month = INSTRUMENTS * 23 * qrp_data::WINDOW_BYTES_PER_CELL;
    view.set_window_bytes(months.map_or(usize::MAX / 2, |m| m * per_month));
}

#[test]
fn chains_give_the_values_of_node_by_node_evaluation() {
    let (_root, mut view, s) = world();
    let programs = compiled(&s);
    let last = s.len() - 1;
    for budget in [None, Some(1), Some(3)] {
        with_budget(&mut view, budget);
        for (from, to) in [(s[30], s[last]), (s[150], s[last]), (s[40], s[41])] {
            let request = Request {
                from,
                to,
                targets: targets(),
                primary_admission: true,
            };
            let expected = without_chains(|| evaluated(&programs, &view, &request, None, false));
            assert!(expected.0.iter().all(|lanes| !lanes.is_empty()));
            let what = format!("{budget:?} {from}..{to}");
            for rooms in [None, Some(2), Some(4), Some(8)] {
                let actual = evaluated(&programs, &view, &request, rooms, false);
                assert_same(&actual, &expected, &format!("{what} rooms {rooms:?}"));
            }
            // As a Strategy Preview evaluates: chunks of lanes to their own sink.
            let unordered = without_chains(|| evaluated(&programs, &view, &request, Some(4), true));
            let actual = evaluated(&programs, &view, &request, Some(4), true);
            assert_same(&actual, &unordered, &format!("{what} unordered"));
        }
    }
}

/// Names the first root and lane that differ.
#[track_caller]
fn assert_same(actual: &(Placed, Vec<usize>), expected: &(Placed, Vec<usize>), what: &str) {
    assert_eq!(actual.1, expected.1, "{what}: same roots");
    for (k, (a, e)) in actual.0.iter().zip(&expected.0).enumerate() {
        assert_eq!(a.len(), e.len(), "{what}: root {k} lanes");
        for ((at, a), (_, e)) in a.iter().zip(e) {
            assert_eq!(a, e, "{what}: root {k} lane {at:?}");
        }
    }
}

/// Each program alone, its lanes as cells, with the evaluation's resume point.
fn alone(view: &View, program: &Program, from: Date, to: Date) -> (Placed, Option<Date>) {
    let request = Request {
        from,
        to,
        targets: targets(),
        primary_admission: true,
    };
    let mut placed: Placed = vec![BTreeMap::new()];
    let (evaluation, _) = evaluate_many(
        &[Root {
            program,
            primary_admission: true,
        }],
        view,
        &request,
        |_, lane| {
            placed[0].insert(
                (lane.first_day, lane.position),
                cells(lane.values, lane.reasons),
            );
        },
        |_| {},
    )
    .unwrap();
    (placed, evaluation.resumed_after)
}

/// Stores the programs' states; returns how many programs have stored nodes.
fn build(view: &View, programs: &[(Program, bool)]) -> usize {
    let items: Vec<Item<'_>> = programs
        .iter()
        .enumerate()
        .map(|(k, (p, _))| Item {
            name: k.to_string(),
            programs: vec![p],
        })
        .collect();
    let report = update(view, &items, &NOW).unwrap();
    report.items.iter().filter(|i| i.nodes > 0).count()
}

/// The derived store's states written by chains are those of node-by-node evaluation:
/// resuming from them (with or without chains) gives a full recompute's values. The chains'
/// window functions start with no cells on the resumed evaluation's first day (their
/// states are never stored).
#[test]
fn chains_resume_from_the_derived_store_as_a_full_recompute() {
    let (root, view, s) = world();
    let programs = compiled(&s);
    let last = s.len() - 1;
    let periods = [
        (s[last], s[last]),
        (s[last - 5], s[last]),
        (s[200], s[last]),
    ];
    let check = |root: &Path, what: &str, stored: usize| {
        let plane = DataPlane::new(root);
        let mut resumed = 0;
        for budget in [None, Some(2)] {
            let mut with = plane.open_view().unwrap();
            let mut without = plane.open_view().unwrap();
            without.set_derived_root(None);
            with_budget(&mut with, budget);
            with_budget(&mut without, budget);
            for (k, (program, _)) in programs.iter().enumerate() {
                for &(from, to) in &periods {
                    let expected = without_chains(|| alone(&without, program, from, to));
                    assert_eq!(expected.1, None);
                    let fused = alone(&with, program, from, to);
                    let plain = without_chains(|| alone(&with, program, from, to));
                    let what = format!("{what} root {k} {from}..{to} {budget:?}");
                    assert_eq!(fused.0, expected.0, "{what} with chains");
                    assert_eq!(plain.0, expected.0, "{what} without chains");
                    if from == to && fused.1.is_some() {
                        resumed += 1;
                    }
                }
            }
        }
        // Every program with a stored node resumes (two window budgets).
        assert!(stored >= 9, "{what}: {stored} stored");
        assert_eq!(resumed, 2 * stored, "{what}: {resumed} resumed");
    };
    // States written with chains.
    let stored = build(&view, &programs);
    check(root.path(), "built with chains", stored);
    // States written node by node.
    std::fs::remove_dir_all(root.path().join("derived")).unwrap();
    let view = DataPlane::new(root.path()).open_view().unwrap();
    let stored = without_chains(|| build(&view, &programs));
    check(root.path(), "built without chains", stored);
}
