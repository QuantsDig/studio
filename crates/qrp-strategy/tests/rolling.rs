//! Previews of several windows of one period (`preview_windows`): each window's summary and
//! records are the ones `preview` gives over the window's days from its cash and Settings
//! alone, with the roles evaluated once over the period.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use common::*;
use qrp_data::View;
use qrp_data::schedule::{Priority, Scheduler, Weight};
use qrp_dsl::{ParamValue, Settings};
use qrp_engine::{Allocation, Decimal};
use qrp_strategy::{
    Definition, PreviewWindow, Summary, WindowRecords, WindowSet, preview, preview_window_sets,
    preview_windows, with_pass_state_bytes, with_set_loop_bytes,
};

const CODES: [&str; 6] = ["13010", "13020", "13030", "13040", "13050", "13060"];

/// The Settings of the windows: the request's, two whose price caps (500 yen) leave the
/// dearer instruments out, and minimum lots 5 and 10 of one budget (caps 400 and 200 yen).
const SETTINGS: [Settings; 5] = [
    Settings {
        target_gross_budget_jpy: 10_000_000,
        minimum_purchasable_lots: 1,
    },
    Settings {
        target_gross_budget_jpy: 100_000,
        minimum_purchasable_lots: 2,
    },
    Settings {
        target_gross_budget_jpy: 50_000,
        minimum_purchasable_lots: 1,
    },
    Settings {
        target_gross_budget_jpy: 200_000,
        minimum_purchasable_lots: 5,
    },
    Settings {
        target_gross_budget_jpy: 200_000,
        minimum_purchasable_lots: 10,
    },
];

fn world() -> World {
    let mut w = World::new("2024-01-04", "2024-09-30");
    let n = w.sessions.len();
    for (i, code) in CODES.iter().enumerate() {
        for k in 0..n {
            let close = 100.0 * (i + 1) as f64 + ((k * 7 + i * 13) % 23) as f64;
            w.bar(code, k, close - 1.5, close);
        }
        w.classify(code);
    }
    w
}

/// The record files of an area (what a window's area holds).
fn records(area: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(area)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| {
            let name = e.file_name().into_string().unwrap();
            !name.ends_with(".values") && !name.ends_with(".reasons") && name != "area.json"
        })
        .filter(|e| !e.file_name().to_string_lossy().starts_with("qualification"))
        .map(|e| {
            (
                e.file_name().into_string().unwrap(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

fn check(
    view: &View,
    definition: &Definition,
    slots: Option<u32>,
    parameters: &[(&str, ParamValue)],
    windows: &[(usize, usize, &str, usize, Option<u32>)],
    days: &[qrp_data::Date],
) -> Vec<f64> {
    // The roles need a few sessions of history.
    let mut request = request(days[5], days[days.len() - 1], "1");
    request.holding.max_positions = slots;
    let root = tempfile::tempdir().unwrap();
    let areas: Vec<PathBuf> = (0..windows.len())
        .map(|k| root.path().join(k.to_string()))
        .collect();
    let rolled: Vec<PreviewWindow<'_>> = windows
        .iter()
        .zip(&areas)
        .map(
            |(&(from, to, cash, settings, positions), area)| PreviewWindow {
                from: days[from],
                to: days[to],
                initial_cash: cash.parse::<Decimal>().unwrap(),
                settings: SETTINGS[settings],
                allocation: positions.map(|max_positions| Allocation {
                    max_positions: Some(max_positions),
                    exit1_ratio: definition.exit1_ratio,
                    ..Allocation::default()
                }),
                area,
                records: WindowRecords::All,
            },
        )
        .collect();
    let results = preview_windows(
        view,
        definition,
        parameters,
        &request,
        &root.path().join("roles"),
        &rolled,
    )
    .unwrap();
    let mut returns = Vec::new();
    for (k, (result, &(from, to, cash, settings, positions))) in
        results.into_iter().zip(windows).enumerate()
    {
        let alone = tempfile::tempdir().unwrap();
        let expected: Summary = preview(
            view,
            &Definition {
                exit_signal: None,
                exit_threshold: None,
                ..definition.clone()
            },
            parameters,
            &qrp_strategy::PreviewRequest {
                holding: qrp_strategy::Holding {
                    max_positions: positions.or(slots),
                    ..Default::default()
                },
                from: days[from],
                to: days[to],
                initial_cash: cash.parse::<Decimal>().unwrap(),
                settings: SETTINGS[settings],
                ..request.clone()
            },
            alone.path(),
            |_| std::ops::ControlFlow::Continue(()),
        )
        .unwrap();
        let summary = result.unwrap();
        assert_eq!(summary, expected, "window {k}");
        let (got, want) = (records(&areas[k]), records(alone.path()));
        assert_eq!(
            got.keys().collect::<Vec<_>>(),
            want.keys().collect::<Vec<_>>(),
            "window {k}"
        );
        for (name, bytes) in &want {
            assert!(got[name] == *bytes, "window {k}: {name}");
        }
        returns.push(summary.result.total_return);
    }
    // The windows trade, and differently.
    assert!(returns.iter().any(|r| *r != 0.0), "{returns:?}");
    assert!(returns.windows(2).any(|r| r[0] != r[1]), "{returns:?}");
    returns
}

#[test]
fn every_window_is_the_preview_of_its_days() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, mut view) = w.open();
    // A block per month, so that windows start and end inside blocks.
    let per_month = CODES.len() * 23 * qrp_data::WINDOW_BYTES_PER_CELL;
    view.set_window_bytes(per_month);
    let n = s.len();
    let windows = [
        (5, n - 1, "100000", 0, None),
        (6, 70, "100000", 0, None),
        (5, 70, "1500", 0, None),
        (22, 140, "100000", 0, None),
        (23, 23, "100000", 0, None),
        (40, n - 1, "2000", 0, None),
        (90, 160, "100000", 0, None),
        // Other Settings: the same days as windows of the request's.
        (5, n - 1, "100000", 1, None),
        (22, 140, "100000", 1, None),
        (6, 70, "100000", 2, None),
        (90, 160, "100000", 2, None),
        (5, n - 1, "1000000", 3, None),
        (40, n - 1, "1000000", 3, None),
        (5, n - 1, "1000000", 4, None),
        (22, 140, "1000000", 4, None),
        // Other limits on the positions in place of the definition's.
        (5, n - 1, "1000000", 0, Some(1)),
        (5, n - 1, "1000000", 0, Some(4)),
        (22, 140, "1000000", 3, Some(3)),
        // The same days and cash under the definition's limit.
        (5, n - 1, "1000000", 0, None),
    ];
    let threshold = definition(
        "linear_score(rolling_mean(s.close, 3) - s.close, -5, 5)",
        "pct_change(s.close, 1) < -0.03",
        0.6,
    );
    check(&view, &threshold, None, &[], &windows, &s);
    // An Exit that reads the held position, and a limit on the positions.
    let positional = Definition {
        exit_signal: None,
        exit_threshold: None,
        ..definition(
            "linear_score(rolling_mean(s.close, 3) - s.close, -5, 5)",
            "s.close < position.entry_price * 0.97 | position.bars_held >= 8",
            0.6,
        )
    };
    let returns = check(&view, &positional, Some(2), &[], &windows, &s);
    // A price cap that leaves instruments out changes the run of the same days: 500 yen
    // against none, and 200 yen (minimum lots 10) against 400 (5).
    assert_ne!(returns[0], returns[7], "{returns:?}");
    assert_ne!(returns[11], returns[13], "{returns:?}");
    // The limit on the positions changes the run of the same days and cash: 1 and 4
    // against the definition's 2.
    assert_ne!(returns[18], returns[15], "{returns:?}");
    assert_ne!(returns[18], returns[16], "{returns:?}");
}

#[test]
fn every_window_of_a_parameter_set_is_the_preview_of_its_days() {
    // The windows of QQL portfolio's grid: one parameter set bound for every window, each
    // set against the Preview of the same set alone.
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let n = s.len();
    let windows = [
        (5, n - 1, "100000", 0, None),
        (22, 140, "100000", 0, None),
        (5, n - 1, "1000000", 3, None),
        (5, n - 1, "1000000", 0, Some(1)),
    ];
    let declared = Definition {
        exit_signal: None,
        exit_threshold: None,
        declarations: format!("$w:3\n{IMPORT}"),
        ..definition(
            "linear_score(rolling_mean(s.close, $w) - s.close, -5, 5)",
            "s.close < position.entry_price * 0.97 | position.bars_held >= 8",
            0.6,
        )
    };
    let two = check(
        &view,
        &declared,
        Some(2),
        &[("w", ParamValue::Int(2))],
        &windows,
        &s,
    );
    let five = check(
        &view,
        &declared,
        Some(2),
        &[("w", ParamValue::Int(5))],
        &windows,
        &s,
    );
    // The sets differ in their runs.
    assert_ne!(two, five);
}

#[test]
fn a_window_outside_the_period_is_refused_alone() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let root = tempfile::tempdir().unwrap();
    let (a, b) = (root.path().join("a"), root.path().join("b"));
    let windows = [
        PreviewWindow {
            from: s[0],
            to: s[30],
            initial_cash: "100000".parse().unwrap(),
            settings: SETTINGS[0],
            allocation: None,
            area: &a,
            records: WindowRecords::All,
        },
        PreviewWindow {
            from: s[20],
            to: s[60],
            initial_cash: "100000".parse().unwrap(),
            settings: SETTINGS[0],
            allocation: None,
            area: &b,
            records: WindowRecords::All,
        },
    ];
    let definition = definition("linear_score(s.close, 0, 1000)", "s.close < 0", 0.5);
    let results = preview_windows(
        &view,
        &definition,
        &[],
        &request(s[10], s[50], "1"),
        &root.path().join("roles"),
        &windows,
    )
    .unwrap();
    assert_eq!(results[0].as_ref().unwrap_err().code, "INVALID_RANGE");
    assert_eq!(results[1].as_ref().unwrap_err().code, "INVALID_RANGE");
}

/// The windows `(from, to, cash, Settings)` (session indices) with their areas.
fn windows_of<'a>(
    s: &[qrp_data::Date],
    spans: &[(usize, usize, &str, usize)],
    areas: &'a [PathBuf],
) -> Vec<PreviewWindow<'a>> {
    spans
        .iter()
        .zip(areas)
        .map(|(&(from, to, cash, settings), area)| PreviewWindow {
            from: s[from],
            to: s[to],
            initial_cash: cash.parse::<Decimal>().unwrap(),
            settings: SETTINGS[settings],
            allocation: None,
            area,
            records: WindowRecords::All,
        })
        .collect()
}

#[test]
fn the_sets_evaluated_together_are_each_set_alone() {
    // QQL portfolio's grid: every set's roles in one evaluation (the nodes without `$w`
    // computed once), or in passes of a few sets each; each set's windows give the
    // summaries and records of that set's `preview_windows` alone. `$w` in a window, in
    // the input of a cross-sectional `rank`, and through a snapshot and a second import.
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let n = s.len();
    let exit = "s.close < position.entry_price * 0.97 | position.bars_held >= 8";
    let cases = [
        Definition {
            exit_signal: None,
            exit_threshold: None,
            declarations: format!("$w:3\n{IMPORT}"),
            ..definition(
                "linear_score(rolling_mean(s.close, $w) - s.close, -5, 5)",
                exit,
                0.6,
            )
        },
        Definition {
            exit_signal: None,
            exit_threshold: None,
            declarations: format!("$w:3\n{IMPORT}"),
            filter: Some("rank(rolling_std(s.close, $w)) > 0.1".into()),
            ..definition("rank(rolling_mean(s.close, $w) - s.close)", exit, 0.4)
        },
        Definition {
            exit_signal: None,
            exit_threshold: None,
            declarations: format!(
                "$w:3\n{IMPORT}\nimport jquants.classification.sector33 as g\nsnapshot mid = rolling_mean(s.close, $w)"
            ),
            ..definition(
                "group_rank(lag(s.close, $w) - s.close, g)",
                "s.close < position.snap.mid * 0.97 | position.bars_held >= 8",
                0.4,
            )
        },
    ];
    let mut request = request(s[5], s[n - 1], "1");
    request.holding.max_positions = Some(2);
    let spans = [(5, n - 1, "100000", 0), (22, 140, "1000000", 3)];
    let bindings = [2, 3, 5].map(|w| vec![("w", ParamValue::Int(w))]);
    // In one pass, and in passes of one set each (no state fits).
    for (c, declared) in cases.iter().enumerate() {
        for pass_bytes in [usize::MAX, 0] {
            let root = tempfile::tempdir().unwrap();
            let dir = |what: &str, k: usize, w: usize| root.path().join(format!("{what}-{k}-{w}"));
            let areas: Vec<Vec<PathBuf>> = (0..bindings.len())
                .map(|k| (0..spans.len()).map(|w| dir("together", k, w)).collect())
                .collect();
            let alone_areas: Vec<Vec<PathBuf>> = (0..bindings.len())
                .map(|k| (0..spans.len()).map(|w| dir("alone", k, w)).collect())
                .collect();
            let windows: Vec<Vec<PreviewWindow<'_>>> =
                areas.iter().map(|a| windows_of(&s, &spans, a)).collect();
            let roles: Vec<PathBuf> = (0..bindings.len()).map(|k| dir("roles", k, 0)).collect();
            let sets: Vec<WindowSet<'_>> = (0..bindings.len())
                .map(|k| WindowSet {
                    definition: declared,
                    parameters: &bindings[k],
                    area: &roles[k],
                    windows: &windows[k],
                })
                .collect();
            let together = with_pass_state_bytes(pass_bytes, || {
                preview_window_sets(&view, &sets, &request).unwrap()
            });
            let mut finals = Vec::new();
            for (k, results) in together.into_iter().enumerate() {
                let alone_windows = windows_of(&s, &spans, &alone_areas[k]);
                let alone = preview_windows(
                    &view,
                    declared,
                    &bindings[k],
                    &request,
                    &dir("alone-roles", k, 0),
                    &alone_windows,
                )
                .unwrap();
                for (w, (got, want)) in results.into_iter().zip(alone).enumerate() {
                    let (got, want) = (got.unwrap(), want.unwrap());
                    let at = format!("case {c} pass bytes {pass_bytes} set {k} window {w}");
                    assert_eq!(got, want, "{at}");
                    let (a, b) = (records(&areas[k][w]), records(&alone_areas[k][w]));
                    assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
                    for (name, bytes) in &b {
                        assert!(a[name] == *bytes, "{at}: {name}");
                    }
                    finals.push((got.result.final_equity, got.counts.fills));
                }
            }
            assert!(
                finals.windows(2).any(|f| f[0] != f[1]),
                "case {c}: {finals:?}"
            );
            assert!(finals.iter().any(|f| f.1 > 0), "case {c}: {finals:?}");
        }
    }
    // A binding refused names its set.
    let roles = tempfile::tempdir().unwrap();
    let no_windows: [PreviewWindow<'_>; 0] = [];
    let set = WindowSet {
        definition: &cases[0],
        parameters: &bindings[0],
        area: roles.path(),
        windows: &no_windows,
    };
    let wrong = vec![("w", ParamValue::Bool(true))];
    let refused = [
        set,
        WindowSet {
            parameters: &wrong,
            ..set
        },
    ];
    let (k, error) = preview_window_sets(&view, &refused, &request).unwrap_err();
    assert_eq!((k, error.code), (1, "DSL_PARAMETER_TYPE"));
}

#[test]
fn a_window_that_writes_fewer_records_has_the_same_summary_and_records() {
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let root = tempfile::tempdir().unwrap();
    let definition = definition("linear_score(s.close, 0, 1000)", "s.close < 0", 0.5);
    let run = |name: &str, kept: WindowRecords<'_>| {
        let area = root.path().join(name);
        let window = PreviewWindow {
            from: s[10],
            to: s[50],
            initial_cash: "100000".parse().unwrap(),
            settings: SETTINGS[0],
            allocation: None,
            area: &area,
            records: kept,
        };
        let summary = preview_windows(
            &view,
            &definition,
            &[],
            &request(s[10], s[50], "1"),
            &root.path().join(format!("{name}-roles")),
            &[window],
        )
        .unwrap()
        .pop()
        .unwrap()
        .unwrap();
        (summary, area)
    };
    let (all, area) = run("all", WindowRecords::All);
    let every = records(&area);
    let saved = qrp_strategy::PreviewArea::open(&area).unwrap();
    let curve = saved.equity_curve().unwrap();
    let holdings = saved.holdings().unwrap();

    let values = OnceLock::new();
    let (summary, area) = run("values", WindowRecords::Values(&values));
    assert_eq!(summary, all);
    assert!(!area.exists(), "a window of values alone writes nothing");
    let values = values.get().unwrap();
    assert_eq!(
        values.equity,
        curve.iter().map(|p| p.equity).collect::<Vec<_>>()
    );
    // What reading the records back gives.
    let positive: Vec<_> = curve.iter().filter(|p| p.equity > 0.0).collect();
    assert_eq!(values.positive_valuations, positive.len());
    let (mut cash, mut top, mut most) = (0.0, 0.0, 0.0_f64);
    for p in &positive {
        let largest = holdings
            .iter()
            .filter(|h| h.as_of == p.as_of)
            .fold(0.0_f64, |m, h| m.max(h.market_value));
        cash += p.cash / p.equity;
        top += largest / p.equity;
        most = most.max(largest / p.equity);
    }
    assert!((values.cash_ratio_sum - cash).abs() < 1e-9);
    assert!((values.top_weight_sum - top).abs() < 1e-9);
    assert!((values.top_weight_max - most).abs() < 1e-12);

    // Without the cells: the same summary but for them, and the same values.
    let lean = OnceLock::new();
    let (summary, area) = run("lean", WindowRecords::ValuesWithoutCells(&lean));
    assert!(summary.unknown_cells.is_empty());
    assert_eq!(
        Summary {
            unknown_cells: all.unknown_cells.clone(),
            ..summary
        },
        all
    );
    assert!(!area.exists());
    assert_eq!(lean.get().unwrap(), values);

    let values = OnceLock::new();
    let (summary, area) = run("both", WindowRecords::ValuesAndAll(&values));
    assert_eq!(summary, all);
    assert_eq!(records(&area), every);
    assert_eq!(values.get().unwrap().equity.len(), curve.len());
}

#[test]
fn sets_whose_day_loops_run_at_once_give_the_results_each_gives_alone() {
    // A grid of six sets (three bindings of `$w`, twice, with and without a window of other
    // Settings) in a job with free lanes: the day loops of the sets run at once, in one at a
    // time (no bytes of block data allowed beyond one set's), and the results and records are
    // each set's alone.
    let w = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let n = s.len();
    let declared = Definition {
        exit_signal: None,
        exit_threshold: None,
        declarations: format!("$w:3\n{IMPORT}"),
        ..definition(
            "linear_score(rolling_mean(s.close, $w) - s.close, -5, 5)",
            "s.close < position.entry_price * 0.97 | position.bars_held >= 8",
            0.6,
        )
    };
    let mut request = request(s[5], s[n - 1], "1");
    request.holding.max_positions = Some(2);
    let spans = [(5, n - 1, "100000", 0), (22, 140, "1000000", 3)];
    let bindings: Vec<Vec<(&str, ParamValue)>> = [2, 3, 5, 4, 6, 3]
        .map(|w| vec![("w", ParamValue::Int(w))])
        .into();
    let alone_root = tempfile::tempdir().unwrap();
    let dir = |root: &Path, what: &str, k: usize, w: usize| root.join(format!("{what}-{k}-{w}"));
    // Each set alone, outside a job (one thread).
    type Alone = (
        Vec<Result<Summary, qrp_strategy::PreviewError>>,
        Vec<BTreeMap<String, Vec<u8>>>,
    );
    let alone: Vec<Alone> = (0..bindings.len())
        .map(|k| {
            let areas: Vec<PathBuf> = (0..spans.len())
                .map(|w| dir(alone_root.path(), "window", k, w))
                .collect();
            let windows = windows_of(&s, &spans, &areas);
            let results = preview_windows(
                &view,
                &declared,
                &bindings[k],
                &request,
                &dir(alone_root.path(), "roles", k, 0),
                &windows,
            )
            .unwrap();
            let files = areas.iter().map(|a| records(a)).collect();
            (results, files)
        })
        .collect();
    for bytes in [usize::MAX, 0] {
        let root = tempfile::tempdir().unwrap();
        let areas: Vec<Vec<PathBuf>> = (0..bindings.len())
            .map(|k| {
                (0..spans.len())
                    .map(|w| dir(root.path(), "window", k, w))
                    .collect()
            })
            .collect();
        let windows: Vec<Vec<PreviewWindow<'_>>> =
            areas.iter().map(|a| windows_of(&s, &spans, a)).collect();
        let roles: Vec<PathBuf> = (0..bindings.len())
            .map(|k| dir(root.path(), "roles", k, 0))
            .collect();
        let sets: Vec<WindowSet<'_>> = (0..bindings.len())
            .map(|k| WindowSet {
                definition: &declared,
                parameters: &bindings[k],
                area: &roles[k],
                windows: &windows[k],
            })
            .collect();
        let scheduler = Scheduler::new(4);
        let together = scheduler
            .submit(Priority::Interactive, Weight::Heavy)
            .run(|_| {
                with_set_loop_bytes(bytes, || {
                    preview_window_sets(&view, &sets, &request).unwrap()
                })
            })
            .unwrap();
        for (k, results) in together.into_iter().enumerate() {
            for (w, (got, want)) in results.into_iter().zip(&alone[k].0).enumerate() {
                let at = format!("loop bytes {bytes} set {k} window {w}");
                assert_eq!(got.unwrap(), *want.as_ref().unwrap(), "{at}");
                let got_files = records(&areas[k][w]);
                assert_eq!(
                    got_files.keys().collect::<Vec<_>>(),
                    alone[k].1[w].keys().collect::<Vec<_>>(),
                    "{at}"
                );
                for (name, content) in &alone[k].1[w] {
                    assert!(got_files[name] == *content, "{at}: {name}");
                }
            }
        }
        // The first set refused (by its order) is the one named, whichever ran first.
        let wrong = vec![("w", ParamValue::Bool(true))];
        let mut refused: Vec<WindowSet<'_>> = sets.clone();
        refused[2].parameters = &wrong;
        refused[4].parameters = &wrong;
        let (k, error) = scheduler
            .submit(Priority::Interactive, Weight::Heavy)
            .run(|_| with_set_loop_bytes(bytes, || preview_window_sets(&view, &refused, &request)))
            .unwrap()
            .unwrap_err();
        assert_eq!((k, error.code), (2, "DSL_PARAMETER_TYPE"));
    }
}
