//! A Preview of a Strategy whose definition changes over the period (`preview_versions`):
//! one version is the plain Preview; versions of one structure decide each day from their
//! own programs (the roles and the held side of the Exit), and a held position goes across
//! the switch; versions of another structure are refused.

mod common;

use std::ops::ControlFlow;

use common::*;
use qrp_data::Date;
use qrp_strategy::{
    Definition, PreviewArea, PreviewVersion, Summary, preview_halted, preview_versions,
};

const BUYS: &str = "digital_score(s.volume, 0, 5000)";
const NEVER: &str = "digital_score(s.volume, 0, 500)";

/// A and B on sessions `0..8`: volume 1000 every day, so an Entry of `BUYS` holds and one of
/// `NEVER` does not.
fn world() -> World {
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
        w.row(B, k, 500.0, 500.0 + k as f64 * 5.0, Some(1000.0), Some(1.0));
    }
    w.classify(A);
    w.classify(B);
    w
}

fn held(entry: &str, exit_held: &str) -> Definition {
    let mut definition = definition(entry, "", 0.5);
    definition.exit_held = Some(exit_held.to_owned());
    definition
}

fn versions<'a>(list: &'a [(Date, &'a Definition)]) -> Vec<PreviewVersion<'a>> {
    list.iter()
        .map(|(from, definition)| PreviewVersion {
            from: *from,
            definition,
            parameters: &[],
        })
        .collect()
}

fn stitched(
    view: &qrp_data::View,
    list: &[(Date, &Definition)],
    request: &qrp_strategy::PreviewRequest,
) -> Result<(tempfile::TempDir, Summary), qrp_strategy::PreviewError> {
    let area = tempfile::tempdir().unwrap();
    let summary = preview_versions(view, &versions(list), request, &[], area.path(), |_| {
        ControlFlow::Continue(())
    })?;
    Ok((area, summary))
}

/// The orders as (decision time, instrument, direction, reason), those decided on `days`.
fn orders(area: &PreviewArea, days: &[Date]) -> Vec<(String, String, String, String)> {
    let decided: Vec<String> = days
        .iter()
        .map(|d| qrp_engine::Moment::decision(*d).to_string())
        .collect();
    area.orders()
        .unwrap()
        .into_iter()
        .filter(|o| decided.contains(&o.decision_time))
        .map(|o| (o.decision_time, o.instrument_id, o.direction, o.reason))
        .collect()
}

#[test]
fn versions_that_are_one_definition_are_the_plain_preview_bit_for_bit() {
    let w = world();
    let s = w.sessions.clone();
    let (_data, view) = w.open();
    let definition = held(BUYS, "position.bars_held >= 2");
    let r = request(s[0], s[7], "400000");
    let plain = tempfile::tempdir().unwrap();
    let want = preview_halted(&view, &definition, &[], &r, &[], plain.path(), |_| {
        ControlFlow::Continue(())
    })
    .unwrap();
    let want_area = PreviewArea::open(plain.path()).unwrap();

    // One version, and versions that start after the period or before it, are the plain
    // Preview.
    for list in [
        vec![(s[0], &definition)],
        vec![(s[7], &definition)],
        vec![(s[0], &definition), (day("2024-12-31"), &definition)],
        vec![(day("2020-01-01"), &definition)],
    ] {
        let (area, got) = stitched(&view, &list, &r).unwrap();
        assert_eq!(got, want);
        let got_area = PreviewArea::open(area.path()).unwrap();
        assert_eq!(got_area.orders().unwrap(), want_area.orders().unwrap());
        assert_eq!(got_area.fills().unwrap(), want_area.fills().unwrap());
    }

    // The same definition twice, with a switch in the middle: the roles are stitched from two
    // evaluations of the halves and the result is the same.
    for at in [1, 3, 4, 6] {
        let (area, got) =
            stitched(&view, &[(s[0], &definition), (s[at], &definition)], &r).unwrap();
        assert_eq!(got, want, "switch at {at}");
        let got_area = PreviewArea::open(area.path()).unwrap();
        assert_eq!(got_area.orders().unwrap(), want_area.orders().unwrap());
        assert_eq!(got_area.fills().unwrap(), want_area.fills().unwrap());
    }
}

#[test]
fn the_entry_of_the_version_of_the_day_decides_the_buys() {
    let w = world();
    let s = w.sessions.clone();
    let (_data, view) = w.open();
    let r = request(s[0], s[7], "400000");
    let buys = held(BUYS, "position.bars_held >= 100");
    let never = held(NEVER, "position.bars_held >= 100");
    let before = &s[..4];
    let after = &s[4..];

    // Buying, then never: the days before the switch are those of the buying version alone,
    // and no BUY is decided after it.
    let alone = run(&view, &buys, &r);
    let (area, _) = stitched(&view, &[(s[0], &buys), (s[4], &never)], &r).unwrap();
    let got = PreviewArea::open(area.path()).unwrap();
    assert!(!orders(&got, before).is_empty());
    assert_eq!(orders(&got, before), orders(&alone.read(), before));
    assert!(orders(&got, after).is_empty(), "{:?}", orders(&got, after));

    // Never, then buying: the first BUY is decided on the switch day.
    let (area, _) = stitched(&view, &[(s[0], &never), (s[4], &buys)], &r).unwrap();
    let got = PreviewArea::open(area.path()).unwrap();
    assert!(orders(&got, before).is_empty());
    let first = orders(&got, after);
    assert!(
        first
            .iter()
            .all(|o| o.2 == "BUY" && o.0 >= qrp_engine::Moment::decision(s[4]).to_string()),
        "{first:?}"
    );
    assert!(
        first
            .iter()
            .any(|o| o.0 == qrp_engine::Moment::decision(s[4]).to_string())
    );
}

#[test]
fn the_held_side_of_the_version_of_the_day_sells_a_position_held_across_the_switch() {
    let w = world();
    let s = w.sessions.clone();
    let (_data, view) = w.open();
    let r = request(s[0], s[7], "400000");
    // Bought from the first decision; the first version never sells, the second sells at once.
    let keeps = held(BUYS, "position.bars_held >= 100");
    let sells = held(BUYS, "position.bars_held >= 0");
    let sells_at = |area: &PreviewArea, days: &[Date]| {
        orders(area, days)
            .into_iter()
            .filter(|o| o.2 == "SELL")
            .count()
    };

    let (area, _) = stitched(&view, &[(s[0], &keeps), (s[5], &sells)], &r).unwrap();
    let got = PreviewArea::open(area.path()).unwrap();
    assert_eq!(sells_at(&got, &s[..5]), 0, "no SELL before the switch");
    assert!(
        sells_at(&got, &s[5..]) > 0,
        "the held side of the second version sells"
    );

    // The first sells at once: it is the second that holds on.
    let (area, _) = stitched(&view, &[(s[0], &sells), (s[5], &keeps)], &r).unwrap();
    let got = PreviewArea::open(area.path()).unwrap();
    assert!(sells_at(&got, &s[..5]) > 0);
    // The Previews of each alone sell on the same days as the stitched one on its own days.
    let alone = run(&view, &sells, &r);
    assert_eq!(orders(&got, &s[..4]), orders(&alone.read(), &s[..4]));
}

#[test]
fn versions_of_another_structure_are_refused_and_an_unordered_list_too() {
    let w = world();
    let s = w.sessions.clone();
    let (_data, view) = w.open();
    let r = request(s[0], s[7], "400000");
    let with_held = held(BUYS, "position.bars_held >= 2");
    let without = definition(BUYS, "s.volume > 5000", 0.5);

    let error = stitched(&view, &[(s[0], &with_held), (s[3], &without)], &r).unwrap_err();
    assert_eq!(error.code, "STRATEGY_VERSION_STRUCTURE_DIFFERS", "{error}");
    // A version no day falls on is not looked at.
    assert!(
        stitched(
            &view,
            &[(s[0], &with_held), (day("2030-01-01"), &without)],
            &r
        )
        .is_ok()
    );

    let error = stitched(&view, &[(s[3], &with_held), (s[3], &with_held)], &r).unwrap_err();
    assert_eq!(error.code, "STRATEGY_VERSIONS_UNORDERED");
    let error = stitched(&view, &[], &r).unwrap_err();
    assert_eq!(error.code, "STRATEGY_VERSIONS_EMPTY");
}

/// The Entry threshold of the version of the day decides the buys: `linear_score(s.volume, 0, 5000)` scores 0.2
/// on every day of the world, so a version with the threshold 0.5 never buys and one with 0.1 buys. A
/// Strategy with a Filter is decided by another path, so both are run.
#[test]
fn the_entry_threshold_of_the_version_of_the_day_decides_the_buys() {
    let w = world();
    let s = w.sessions.clone();
    let (_data, view) = w.open();
    let r = request(s[0], s[7], "400000");
    for filter in [None, Some("s.volume > 0")] {
        let version = |threshold: f64| {
            let mut d = held(
                "linear_score(s.volume, 0, 5000)",
                "position.bars_held >= 100",
            );
            d.entry_threshold = qrp_strategy::Threshold::Value(threshold);
            d.filter = filter.map(str::to_owned);
            d
        };
        let (high, low) = (version(0.5), version(0.1));
        let before = &s[..4];
        let after = &s[4..];

        // High, then low: no BUY is decided before the switch, and the first is decided on it.
        let (area, _) = stitched(&view, &[(s[0], &high), (s[4], &low)], &r).unwrap();
        let got = PreviewArea::open(area.path()).unwrap();
        assert!(orders(&got, before).is_empty(), "{filter:?}");
        let first = orders(&got, after);
        assert!(
            first
                .iter()
                .any(|o| o.0 == qrp_engine::Moment::decision(s[4]).to_string()),
            "{filter:?} {first:?}"
        );

        // Low, then high: the days before the switch are those of the low one alone.
        let (area, _) = stitched(&view, &[(s[0], &low), (s[4], &high)], &r).unwrap();
        let got = PreviewArea::open(area.path()).unwrap();
        let alone = run(&view, &low, &r);
        assert!(!orders(&got, before).is_empty(), "{filter:?}");
        assert_eq!(orders(&got, before), orders(&alone.read(), before));
        assert!(
            orders(&got, after).iter().all(|o| o.2 != "BUY"),
            "{filter:?} no BUY after the switch to the high one"
        );
    }
}
