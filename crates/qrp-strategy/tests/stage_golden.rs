//! What the first stage of a two-stage Exit (exit1) does today, held fixed so the multi-stage
//! Exit (position-scale design, stage B) can be built on it without moving a result: a
//! Strategy with an exit1 and no added lot (`add_buy` unset or `forbid`) gives, under the new
//! stages, the same summary and area files bit for bit. The hashes below were taken from the
//! code before `exit1`/`exit1_ratio` became `exit_stages`.
//!
//! Which runs moved on purpose (the stage's share counted from the first BUY, not from what is
//! held now; position-scale design §2.3): a run that buys again a held instrument, which is
//! the default rule without a holding limit (`add_buy` unset and no `max_positions`, the adds of
//! quantity-engine.md §4.1) and `merge`. Before: `exit1 half` 0x622953dc4cd5209f (105 fills),
//! `exit1 0.3` 0xe2c4f229b8351028 (71), `merge` 0xa7bf454b1d392218 (194). Their new values are
//! pinned below. A run with a holding limit and `forbid` did not move. `lots` moved
//! twice: its trades count the holding (R55), and its first stage is the holding's (R56).

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::*;
use qrp_dsl::ParamValue;
use qrp_engine::AddBuy;
use std::ops::ControlFlow;

use qrp_strategy::{DayEvent, Definition, PreviewSet, Progress, Summary, Threshold, preview_sets};

const CODES: [&str; 6] = ["13010", "13020", "13030", "13040", "13050", "13060"];

/// Nine months of six instruments with a split and some days without a row.
fn world() -> World {
    let mut w = World::new("2024-01-01", "2024-09-30");
    let n = w.sessions.len();
    for (i, code) in CODES.iter().enumerate() {
        let mut scale = 1.0;
        for k in 0..n {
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
            w.master(code, k);
        }
    }
    w
}

fn definition(exit1: Option<&str>, ratio: Option<f64>) -> Definition {
    qrp_strategy::script::split_held(&Definition {
        chart_reads: Vec::new(),
        exit_held: None,
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: format!("$n:2\n$th:0.4\n{IMPORT}"),
        filter: None,
        entry: "linear_score(rolling_mean(pct_change(s.close,1),$n),-0.1,0.1)".into(),
        exit: "s.close < position.entry_price * 0.96 | position.bars_held >= 15".into(),
        exit1: exit1.map(str::to_owned),
        entry_threshold: Threshold::Parameter("th".into()),
        exit1_ratio: ratio,
        exit_more_ratios: Vec::new(),
    })
}

#[derive(Default)]
struct Done(Option<Result<Summary, qrp_strategy::PreviewError>>);

impl Progress for Done {
    fn day(&mut self, _: usize, _: DayEvent<'_>) -> ControlFlow<()> {
        ControlFlow::Continue(())
    }

    fn done(&mut self, _: usize, result: &Result<Summary, qrp_strategy::PreviewError>) {
        self.0 = Some(result.clone());
    }
}

/// FNV-1a over bytes: stable across runs and platforms.
fn fnv(hash: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *hash ^= u64::from(*b);
        *hash = hash.wrapping_mul(0x100000001b3);
    }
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

/// The hash of the summary and every area file of one run, and its fill count.
fn digest(definition: &Definition, add_buy: Option<AddBuy>, slots: Option<u32>) -> (u64, u64) {
    let (_root, view) = world().open();
    let s = world().sessions;
    let area = tempfile::tempdir().unwrap();
    let parameters = vec![("n", ParamValue::Int(2)), ("th", ParamValue::Number(0.4))];
    let batch = [PreviewSet {
        definition,
        parameters: &parameters,
        area: area.path(),
    }];
    let mut request = request(s[5], s[s.len() - 1], "100000");
    request.holding.add_buy = add_buy;
    if add_buy.is_some() {
        request.sizing = qrp_engine::Sizing::AtDecision(qrp_engine::BuyHold::UpperLimit);
    }
    request.holding.max_positions = slots;
    let mut done = Done::default();
    preview_sets(&view, &batch, &request, &mut done);
    let summary = done.0.unwrap().expect("the run succeeds");
    let mut hash = 0xcbf29ce484222325_u64;
    fnv(&mut hash, format!("{summary:?}").as_bytes());
    for (name, bytes) in files(area.path()) {
        fnv(&mut hash, name.as_bytes());
        fnv(&mut hash, &bytes);
    }
    (hash, summary.counts.fills)
}

/// A case: its name, definition, `add_buy`, holding limit and the expected (hash, fills).
type Case = (
    &'static str,
    Definition,
    Option<AddBuy>,
    Option<u32>,
    (u64, u64),
);

const EXIT1: &str = "s.close >= position.entry_price * 1.02 | position.bars_held >= 6";

#[test]
fn an_exit1_without_an_added_lot_is_held_fixed() {
    let cases: Vec<Case> = vec![
        (
            "no exit1",
            definition(None, None),
            None,
            None,
            (0x927e79a122703552, 55),
        ),
        (
            "exit1 half",
            definition(Some(EXIT1), None),
            None,
            None,
            (0xe3883a2389e9e7c9, 99),
        ),
        (
            "exit1 0.3",
            definition(Some(EXIT1), Some(0.3)),
            None,
            None,
            (0x41c1903be103de3d, 65),
        ),
        (
            "exit1 0.7 two slots",
            definition(Some(EXIT1), Some(0.7)),
            None,
            Some(2),
            (0x59b1b818e0883b85, 79),
        ),
        (
            "exit1 half forbid",
            definition(Some(EXIT1), None),
            Some(AddBuy::Forbid),
            None,
            (0x8ecba1f45665b859, 161),
        ),
    ];
    let mut bad = Vec::new();
    for (name, definition, add_buy, slots, expected) in cases {
        let got = digest(&definition, add_buy, slots);
        eprintln!("{name}: {:#018x} fills {}", got.0, got.1);
        if got != expected {
            bad.push(name);
        }
    }
    assert!(bad.is_empty(), "moved: {bad:?}");
}

#[test]
fn the_runs_that_add_are_pinned_too() {
    let half = definition(Some(EXIT1), None);
    let merge = digest(&half, Some(AddBuy::Merge), None);
    assert_eq!(merge, (0x57a5b593139a0bc0, 137), "merge: {merge:#x?}");
    // `lots`: the first stage is the holding's (once, from the oldest lot), so fewer sells than
    // when each lot sold its own (215 fills, old digests 0xfeb2494426a47387 before the trades
    // were counted per holding and 0xa1171ff8917226b3 after).
    let lots = digest(&half, Some(AddBuy::Lots), None);
    assert_eq!(lots, (0x713c6ebbb8228a2d, 191), "lots: {lots:#x?}");
}
