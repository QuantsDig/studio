//! The Entry threshold of the version of the day when every day is decided cell by cell (the
//! switch is process-wide, so this is the only test of its file; the column day loop is
//! checked in `versions.rs`): the buys follow the threshold of their day's version here too.

mod common;

use std::ops::ControlFlow;

use common::*;
use qrp_strategy::{PreviewArea, PreviewVersion, decide_cell_by_cell, preview_versions};

fn version(threshold: f64) -> qrp_strategy::Definition {
    let mut d = definition(
        "linear_score(s.volume, 0, 5000)",
        "s.volume > 5000",
        threshold,
    );
    d.exit_held = Some("position.bars_held >= 100".to_owned());
    d
}

#[test]
fn the_threshold_of_the_version_of_the_day_decides_the_buys_cell_by_cell() {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..8 {
        w.row(
            A,
            k,
            1000.0,
            1000.0 + k as f64 * 10.0,
            Some(1000.0),
            Some(1.0),
        );
    }
    w.classify(A);
    let s = w.sessions.clone();
    let (_data, view) = w.open();
    let r = request(s[0], s[7], "400000");
    let (high, low) = (version(0.5), version(0.1));
    let decided_on = |area: &PreviewArea, from: usize, to: usize| {
        let days: Vec<String> = s[from..to]
            .iter()
            .map(|d| qrp_engine::Moment::decision(*d).to_string())
            .collect();
        area.orders()
            .unwrap()
            .iter()
            .filter(|o| o.direction == "BUY" && days.contains(&o.decision_time))
            .count()
    };
    let run = |list: [&qrp_strategy::Definition; 2]| {
        let area = tempfile::tempdir().unwrap();
        let versions = [
            PreviewVersion {
                from: s[0],
                definition: list[0],
                parameters: &[],
            },
            PreviewVersion {
                from: s[4],
                definition: list[1],
                parameters: &[],
            },
        ];
        preview_versions(&view, &versions, &r, &[], area.path(), |_| {
            ControlFlow::Continue(())
        })
        .unwrap();
        let read = PreviewArea::open(area.path()).unwrap();
        (area, read)
    };

    decide_cell_by_cell(true);
    let (_a, high_then_low) = run([&high, &low]);
    let (_b, low_then_high) = run([&low, &high]);
    decide_cell_by_cell(false);

    assert_eq!(decided_on(&high_then_low, 0, 4), 0);
    assert!(decided_on(&high_then_low, 4, 8) > 0);
    assert!(decided_on(&low_then_high, 0, 4) > 0);
    assert_eq!(decided_on(&low_then_high, 4, 8), 0);
}
