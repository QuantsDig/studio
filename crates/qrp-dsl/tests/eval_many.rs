//! Several expressions evaluated as one plan (`evaluate_many`, the Strategy sweep): each
//! root's output is the one `evaluate` gives it alone, and roots with the same canonical
//! form (parameters by value, not by name; declarations by interface, not by alias) are
//! output once.

mod common;

use common::*;
use std::collections::BTreeMap;

use qrp_dsl::{
    Mode, ParamValue, Program, Request, Root, STORED_CELLS, Targets, evaluate, evaluate_many,
    evaluate_many_unordered, evaluate_many_unordered_in_blocks, lane_states,
};

const CODES: [&str; 4] = ["13010", "72030", "67580", "99840"];

fn compile_with(source: &str, values: &[(&str, ParamValue)]) -> Program {
    Program::compile(source, Mode::Feature, values).unwrap_or_else(|d| panic!("{source}: {d:?}"))
}

/// A source, its parameter values and whether its output is admitted by the universe.
type Source = (String, Vec<(&'static str, ParamValue)>, bool);

/// Values and reason codes of every lane of one output.
type Lanes = Vec<(String, Vec<Option<u64>>, Vec<Option<&'static str>>)>;

fn lanes_of(
    lane: qrp_dsl::LaneOutput<'_>,
) -> (String, Vec<Option<u64>>, Vec<Option<&'static str>>) {
    (
        lane.target.to_owned(),
        lane.values
            .iter()
            .zip(lane.reasons)
            .map(|(v, r)| r.is_none().then_some(v.to_bits()))
            .collect(),
        lane.reasons.iter().map(|r| r.map(|r| r.code())).collect(),
    )
}

#[test]
fn a_batch_gives_each_root_its_own_values_and_shares_equal_roots() {
    let mut w = World::new("2024-01-01", "2024-03-29");
    let n = w.sessions.len();
    for (i, code) in CODES.iter().enumerate() {
        let closes: Vec<Option<f64>> = (0..n)
            // The last instrument misses a row now and then, so that windows and prefixes
            // see gaps.
            .map(|t| (i < 3 || t % 11 != 5).then(|| 100.0 + ((t * 7 + i * 13) % 17) as f64))
            .collect();
        w.closes(code, &closes);
        // Classified from the 5th session on: earlier days are outside the universe.
        for d in w.sessions.clone().into_iter().skip(4) {
            w.master_row(
                code,
                d,
                Some(if i % 2 == 0 { "0050" } else { "3700" }),
                "011",
            );
        }
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let start = format!("start=\"{}T00:00:00+00:00\"", s[0]);
    let sources: Vec<Source> = vec![
        // 0: a parameter by value.
        (
            format!("$p:2\ninput primary c: equity_bar\nrolling_mean(100*wilder_mean(c.close,$p,{start}),3)"),
            vec![("p", ParamValue::Int(5))],
            true,
        ),
        // 1: the same with another parameter name, alias and value written literally.
        (
            format!("input primary x: equity_bar\nrolling_mean(100*wilder_mean(x.close,5,{start}),3)"),
            vec![],
            true,
        ),
        // 2: another value.
        (
            format!("$p:2\ninput primary c: equity_bar\nrolling_mean(100*wilder_mean(c.close,$p,{start}),3)"),
            vec![("p", ParamValue::Int(8))],
            true,
        ),
        // 3: root 0 without the universe mask.
        (
            format!("$p:2\ninput primary c: equity_bar\nrolling_mean(100*wilder_mean(c.close,$p,{start}),3)"),
            vec![("p", ParamValue::Int(5))],
            false,
        ),
        // 4..: cross-sectional nodes, taken in groups.
        (
            "input primary c: equity_bar\nrank(rolling_mean(c.close,2))".into(),
            vec![],
            true,
        ),
        (
            "input primary c: equity_bar\nrank(rolling_mean(c.close,3)) - rank(pct_change(c.close,1))".into(),
            vec![],
            true,
        ),
        (
            "input primary c: equity_bar\ninput s: sector33\ngroup_rank(pct_change(c.close,1), s)".into(),
            vec![],
            true,
        ),
        (
            "input primary c: equity_bar\npct_change(c.close,1) < -0.02".into(),
            vec![],
            false,
        ),
    ];
    let programs: Vec<Program> = sources
        .iter()
        .map(|(source, values, _)| compile_with(source, values))
        .collect();
    let request = Request {
        from: s[3],
        to: s[n - 1],
        targets: Targets::Instruments(CODES.iter().map(|c| format!("JP_{}", &c[..4])).collect()),
        primary_admission: true,
    };
    let alone: Vec<Lanes> = programs
        .iter()
        .zip(&sources)
        .map(|(program, (_, _, admission))| {
            let request = Request {
                primary_admission: *admission,
                ..request.clone()
            };
            let mut lanes = Vec::new();
            evaluate(program, &view, &request, |lane| lanes.push(lanes_of(lane))).unwrap();
            lanes
        })
        .collect();
    let roots: Vec<Root<'_>> = programs
        .iter()
        .zip(&sources)
        .map(|(program, (_, _, admission))| Root {
            program,
            primary_admission: *admission,
        })
        .collect();
    let mut batch: Vec<Lanes> = vec![Vec::new(); roots.len()];
    let (evaluation, same_as) = evaluate_many(
        &roots,
        &view,
        &request,
        |k, lane| batch[k].push(lanes_of(lane)),
        |_| {},
    )
    .unwrap();
    assert_eq!(evaluation.sessions, s[3..].to_vec());
    assert_eq!(same_as, vec![0, 0, 2, 3, 4, 5, 6, 7]);
    for (k, expected) in alone.iter().enumerate() {
        let got = &batch[same_as[k]];
        assert_eq!(got, expected, "root {k}");
    }
    // Every root's values are bit-identical to its evaluation alone; the masked and
    // unmasked roots of one node differ.
    assert_ne!(alone[0], alone[3]);
    assert_ne!(alone[0], alone[2]);
}

/// Every root's lanes as `evaluate_many` outputs them (with the counts of the
/// cross-sectional nodes), and its error, run as a job of a scheduler with `rooms` rooms
/// (so that chunks of lanes run on the free rooms) or outside any job.
fn many_in(
    roots: &[Root<'_>],
    view: &qrp_data::View,
    request: &Request,
    rooms: Option<usize>,
) -> (Vec<Vec<(String, String)>>, Option<String>) {
    use qrp_data::schedule::{Priority, Scheduler, Weight};
    let mut out: Vec<Vec<(String, String)>> = vec![Vec::new(); roots.len()];
    let mut run = || {
        evaluate_many(
            roots,
            view,
            request,
            |k, lane| {
                let counts = format!("{:?} {:?}", lane.admitted, lane.excluded);
                out[k].push((format!("{:?} {}", lanes_of(lane), counts), String::new()));
            },
            |_| {},
        )
        .err()
        .map(|e| format!("{} {}", e.code, e.message))
    };
    let error = match rooms {
        None => run(),
        Some(rooms) => Scheduler::new(rooms)
            .submit(Priority::Batch, Weight::Heavy)
            .run(|_| run())
            .unwrap(),
    };
    (out, error)
}

/// Runs `f` on nine roots over 200 instruments, enough lanes for 7 chunks: more than the
/// helpers of the parallel limit, so that 8 rooms take more of them.
fn with_many_lanes(f: impl FnOnce(&[Root<'_>], &qrp_data::View, &Request)) {
    let mut w = World::new("2024-01-01", "2024-03-29");
    let n = w.sessions.len();
    let codes: Vec<String> = (0..200).map(|i| format!("{:04}0", 1301 + i)).collect();
    for (i, code) in codes.iter().enumerate() {
        let closes: Vec<Option<f64>> = (0..n)
            .map(|t| (i % 4 != 3 || t % 11 != 5).then(|| 100.0 + ((t * 7 + i * 13) % 17) as f64))
            .collect();
        w.closes(code, &closes);
        for d in w.sessions.clone().into_iter().skip(i % 6) {
            w.master_row(
                code,
                d,
                Some(if i % 2 == 0 { "0050" } else { "3700" }),
                "011",
            );
        }
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let start = format!("start=\"{}T00:00:00+00:00\"", s[0]);
    let sources = [
        format!("input primary c: equity_bar\nrolling_mean(100*wilder_mean(c.close,5,{start}),3)"),
        format!(
            "input primary c: equity_bar\nlinear_score(wilder_mean(c.close,8,{start}),100,110)"
        ),
        "input primary c: equity_bar\nrank(rolling_mean(c.close,3)) - rank(pct_change(c.close,1))"
            .to_owned(),
        "input primary c: equity_bar\ninput s: sector33\ngroup_rank(pct_change(c.close,1), s)"
            .to_owned(),
        "input primary c: equity_bar\npct_change(c.close,1) < -0.02".to_owned(),
        // A stateful argument of a cross-sectional node, read by a root too.
        format!("input primary c: equity_bar\nrank(100*wilder_mean(c.close,5,{start}))"),
        "input primary c: equity_bar\ntop_n(pct_change(c.close,1), 10) * c.close".to_owned(),
        "input primary c: equity_bar\ninput s: sector33\nrolling_mean(pct_change(c.close,1) - group_mean(pct_change(c.close,1), s), 3) - lag(mean(pct_change(c.close,1)), 1)"
            .to_owned(),
        format!(
            "input primary c: equity_bar\nrolling_corr(c.close,lag(c.close,1),3) * cumulative_sum(c.close,{start})"
        ),
    ];
    let programs: Vec<Program> = sources.iter().map(|s| compile_with(s, &[])).collect();
    let roots: Vec<Root<'_>> = programs
        .iter()
        .enumerate()
        .map(|(k, program)| Root {
            program,
            primary_admission: k != 4,
        })
        .collect();
    let request = Request {
        from: s[3],
        to: s[n - 1],
        targets: Targets::Instruments(codes.iter().map(|c| format!("JP_{}", &c[..4])).collect()),
        primary_admission: true,
    };
    f(&roots, &view, &request);
}

#[test]
fn chunks_of_lanes_on_free_rooms_give_what_one_thread_gives() {
    with_many_lanes(|roots, view, request| {
        let alone = many_in(roots, view, request, None);
        assert_eq!(alone.1, None);
        let Targets::Instruments(targets) = &request.targets else {
            unreachable!()
        };
        assert_eq!(alone.0[0].len(), targets.len());
        for rooms in [2, 4, 8] {
            assert_eq!(
                many_in(roots, view, request, Some(rooms)),
                alone,
                "{rooms} rooms"
            );
        }
    });
}

/// Per root, each lane's values and reasons by (window's first day, target position).
type Placed = Vec<BTreeMap<(usize, usize), String>>;

/// `evaluate_many_unordered` with `rooms` rooms (or outside any job): its lanes put in
/// place, and how many came in chunks.
fn placed_in(
    roots: &[Root<'_>],
    view: &qrp_data::View,
    request: &Request,
    rooms: Option<usize>,
) -> (Placed, usize) {
    use qrp_data::schedule::{Priority, Scheduler, Weight};
    use std::sync::Mutex;
    let cell = |v: &f64, r: &Option<qrp_dsl::Reason>| format!("{:x}{r:?}", v.to_bits());
    let ordered: Mutex<Placed> = Mutex::new(vec![BTreeMap::new(); roots.len()]);
    let chunked: Mutex<(Placed, usize)> = Mutex::new((vec![BTreeMap::new(); roots.len()], 0));
    let run = || {
        evaluate_many_unordered(
            roots,
            view,
            request,
            |k, lane| {
                let cells: Vec<String> = lane
                    .values
                    .iter()
                    .zip(lane.reasons)
                    .map(|(v, r)| cell(v, r))
                    .collect();
                ordered.lock().unwrap()[k].insert((lane.first_day, lane.position), cells.join(","));
            },
            &|k, chunk| {
                let days = chunk.values.len() / chunk.lanes;
                let mut placed = chunked.lock().unwrap();
                placed.1 += 1;
                for l in 0..chunk.lanes {
                    let range = l * days..(l + 1) * days;
                    let cells: Vec<String> = chunk.values[range.clone()]
                        .iter()
                        .zip(&chunk.reasons[range])
                        .map(|(v, r)| cell(v, r))
                        .collect();
                    let at = (chunk.first_day, chunk.position + l);
                    assert!(placed.0[k].insert(at, cells.join(",")).is_none());
                }
            },
            |_| {},
        )
        .unwrap();
    };
    match rooms {
        None => run(),
        Some(rooms) => Scheduler::new(rooms)
            .submit(Priority::Batch, Weight::Heavy)
            .run(|_| run())
            .unwrap(),
    }
    let mut placed = ordered.into_inner().unwrap();
    let (chunked, chunks) = chunked.into_inner().unwrap();
    for (all, more) in placed.iter_mut().zip(chunked) {
        for (at, cells) in more {
            assert!(all.insert(at, cells).is_none(), "a lane given twice");
        }
    }
    (placed, chunks)
}

/// Lanes given in chunks from the free rooms, put in place by their position, are the
/// lanes one thread gives in order.
#[test]
fn unordered_chunks_put_in_place_are_what_one_thread_gives() {
    with_many_lanes(|roots, view, request| {
        let (alone, chunks) = placed_in(roots, view, request, None);
        assert_eq!(chunks, 0);
        for rooms in [2, 4, 8] {
            let (placed, chunks) = placed_in(roots, view, request, Some(rooms));
            assert!(chunks > 0, "{rooms} rooms");
            assert_eq!(placed, alone, "{rooms} rooms");
        }
    });
}

/// An error in a lane of a later chunk: the lanes before it are output, as on one thread.
#[test]
fn an_error_in_a_chunk_stops_after_the_lanes_before_it() {
    let mut w = World::new("2024-01-01", "2024-03-29");
    let n = w.sessions.len();
    let codes: Vec<String> = (0..90).map(|i| format!("{:04}0", 1301 + i)).collect();
    for (i, code) in codes.iter().enumerate() {
        let closes: Vec<Option<f64>> = (0..n).map(|t| Some(100.0 + ((t + i) % 9) as f64)).collect();
        w.closes(code, &closes);
        w.classify(code, Some("0050"));
    }
    // A price row on a Saturday of instrument 70: the evaluation refuses it there.
    w.bar(
        &codes[70],
        day("2024-02-03"),
        Some(100.0),
        Some(1000.0),
        Some(1.0),
    );
    // And a later one of instrument 80, which one thread does not reach.
    w.bar(
        &codes[80],
        day("2024-02-10"),
        Some(100.0),
        Some(1000.0),
        Some(1.0),
    );
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    // A root's lanes, and the argument of a cross-sectional node (no lane is output).
    for (source, lanes) in [
        ("rolling_mean(c.close,3) - c.close", true),
        ("rank(rolling_mean(c.close,3))", false),
    ] {
        let program = compile_with(&format!("input primary c: equity_bar\n{source}"), &[]);
        an_error_is_the_one_thread_one(&program, &view, &s, &codes, lanes);
    }
}

fn an_error_is_the_one_thread_one(
    program: &Program,
    view: &qrp_data::View,
    s: &[qrp_data::Date],
    codes: &[String],
    lanes: bool,
) {
    let n = s.len();
    let roots = [Root {
        program,
        primary_admission: true,
    }];
    let request = Request {
        from: s[3],
        to: s[n - 1],
        targets: Targets::Instruments(codes.iter().map(|c| format!("JP_{}", &c[..4])).collect()),
        primary_admission: true,
    };
    let alone = many_in(&roots, view, &request, None);
    assert!(
        alone
            .1
            .as_deref()
            .is_some_and(|e| e.starts_with("DSL_UNRESOLVED_CALENDAR")),
        "{alone:?}"
    );
    assert_eq!(!alone.0[0].is_empty(), lanes);
    for rooms in [2, 4, 8] {
        assert_eq!(
            many_in(&roots, view, &request, Some(rooms)),
            alone,
            "{rooms} rooms"
        );
    }
}

/// Nodes of one function over the same input that differ only in their window or period
/// are evaluated together (`wilder_mean`s side by side in one pass): every root's values are
/// those it has alone, where no node has a sibling, over windows of one month and of the
/// whole period, on one thread and with chunks of lanes on 2 and 4 rooms.
#[test]
fn siblings_evaluated_together_give_the_values_of_each_alone() {
    let mut w = World::new("2023-10-02", "2024-06-28");
    let n = w.sessions.len();
    let codes: Vec<String> = (0..70).map(|i| format!("{:04}0", 1301 + i)).collect();
    for (i, code) in codes.iter().enumerate() {
        let closes: Vec<Option<f64>> = (0..n)
            // Some instruments miss rows, before and after the prefixes are seeded.
            .map(|t| {
                (i % 5 != 2 || t % 37 != 9).then(|| 100.0 + ((t * 7 + i * 13) % 19) as f64 * 0.5)
            })
            .collect();
        w.closes(code, &closes);
        for d in w.sessions.clone().into_iter().skip(i % 4) {
            w.master_row(
                code,
                d,
                Some(if i % 2 == 0 { "0050" } else { "3700" }),
                "011",
            );
        }
    }
    let s = w.sessions.clone();
    let (_root, mut view) = w.open();
    let bar = "input primary c: equity_bar\n";
    let start = format!("start=\"{}T00:00:00+00:00\"", s[0]);
    let late = format!("start=\"{}T00:00:00+00:00\"", s[30]);
    let mut sources: Vec<String> = Vec::new();
    // The sweep's Entry for 11 periods (more than run side by side at once).
    for day in [2, 5, 8, 11, 14, 17, 20, 23, 26, 29, 59] {
        sources.push(format!(
            "{bar}linear_score(rolling_mean(100*wilder_mean(c.close,{day},{start}),3),30,70)"
        ));
    }
    // Another start, and an input with unknown cells.
    for day in [3, 4, 9] {
        sources.push(format!("{bar}wilder_mean(c.close,{day},{late})"));
        sources.push(format!(
            "{bar}wilder_mean(pct_change(c.close,1),{day},{late})"
        ));
    }
    // Windows of one rolling function over the same input, short and long.
    for window in [1, 2, 3, 5, 8, 9, 30] {
        sources.push(format!("{bar}rolling_mean(c.close,{window})"));
        sources.push(format!("{bar}rolling_sum(pct_change(c.close,1),{window})"));
    }
    for window in [2, 4, 21] {
        sources.push(format!("{bar}rolling_std(c.close,{window})"));
    }
    let programs: Vec<Program> = sources.iter().map(|s| compile_with(s, &[])).collect();
    let roots: Vec<Root<'_>> = programs
        .iter()
        .map(|program| Root {
            program,
            primary_admission: true,
        })
        .collect();
    let request = Request {
        from: s[45],
        to: s[n - 1],
        targets: Targets::Instruments(codes.iter().map(|c| format!("JP_{}", &c[..4])).collect()),
        primary_admission: true,
    };
    for months in [None, Some(1)] {
        // A window of `m` months costs this many bytes per month for the instruments.
        let per_month = codes.len() * 23 * qrp_data::WINDOW_BYTES_PER_CELL;
        view.set_window_bytes(months.map_or(usize::MAX / 2, |m| m * per_month));
        let alone: Vec<Vec<(String, String)>> = programs
            .iter()
            .map(|program| {
                let mut lanes = Vec::new();
                evaluate(program, &view, &request, |lane| {
                    let counts = format!("{:?} {:?}", lane.admitted, lane.excluded);
                    lanes.push((format!("{:?} {}", lanes_of(lane), counts), String::new()));
                })
                .unwrap();
                lanes
            })
            .collect();
        assert!(
            alone
                .iter()
                .all(|lanes| lanes.iter().any(|l| l.0.contains("Some("))),
            "every root has known values"
        );
        for rooms in [None, Some(2), Some(4), Some(8)] {
            let (together, error) = many_in(&roots, &view, &request, rooms);
            assert_eq!(error, None);
            for (k, expected) in alone.iter().enumerate() {
                assert_eq!(
                    &together[k], expected,
                    "{} {months:?} {rooms:?}",
                    sources[k]
                );
            }
        }
        // Lanes given unordered (in chunks on the free rooms) are those of each root alone.
        let each: Vec<_> = (0..roots.len())
            .map(|k| {
                placed_in(&roots[k..k + 1], &view, &request, None)
                    .0
                    .remove(0)
            })
            .collect();
        for rooms in [None, Some(2), Some(4), Some(8)] {
            let (placed, _) = placed_in(&roots, &view, &request, rooms);
            for (k, expected) in each.iter().enumerate() {
                assert_eq!(&placed[k], expected, "{} {months:?} {rooms:?}", sources[k]);
            }
        }
        // The blocks given before any lane are the first output days of the windows, and
        // every lane of a window is one of them, whole.
        let blocks: std::sync::Mutex<Option<Vec<usize>>> = std::sync::Mutex::new(None);
        let mut firsts = Vec::new();
        let mut lanes = Vec::new();
        let (evaluation, _) = evaluate_many_unordered_in_blocks(
            &roots,
            &view,
            &request,
            |_, lane| {
                assert!(
                    blocks.lock().unwrap().is_some(),
                    "the blocks come before the lanes"
                );
                lanes.push((lane.first_day, lane.values.len()));
            },
            &|_, chunk| assert!(blocks.lock().unwrap().is_some() && chunk.lanes > 0),
            &mut |given| *blocks.lock().unwrap() = Some(given.to_vec()),
            |window| firsts.push(window.first_day),
        )
        .unwrap();
        let blocks = blocks.into_inner().unwrap().unwrap();
        assert_eq!(blocks, firsts, "{months:?}");
        assert_eq!(blocks.len() > 1, months.is_some(), "{months:?}");
        let ends: Vec<usize> = blocks[1..]
            .iter()
            .copied()
            .chain([evaluation.sessions.len()])
            .collect();
        for (first, len) in lanes {
            let b = blocks.iter().position(|start| *start == first).unwrap();
            assert_eq!(first + len, ends[b], "{months:?}");
        }
    }
}

#[test]
fn the_states_of_expressions_together_are_counted_once() {
    // What evaluating several expressions at once carries per instrument: a node they
    // share once, read by each; a market node and pointwise nodes not at all.
    let w = |w: i64| [("w", ParamValue::Int(w))];
    let a = compile_with(
        "$w:3\ninput primary s: equity_bar\ninput fx: usdjpy\n(rolling_mean(s.close, 20) - lag(s.close, $w)) / s.close + rolling_max(fx.rate, 50) / fx.rate",
        &w(3),
    );
    let b = compile_with(
        "$w:3\ninput primary s: equity_bar\nrolling_mean(s.close, 20) - lag(s.close, $w)",
        &w(5),
    );
    let c = compile_with(
        "input primary s: equity_bar\nrank(rolling_mean(s.close, 20)) > 0.5 & s.close >= cumulative_max(s.close, start=\"2024-01-04T00:00:00Z\")",
        &[],
    );
    let mut states = lane_states(&[&a, &b, &c]);
    states.sort();
    assert_eq!(
        states,
        vec![
            (3, vec![0]),
            (STORED_CELLS, vec![2]),
            (5, vec![1]),
            (19, vec![0, 1, 2])
        ]
    );
}
