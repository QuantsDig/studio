//! The trading unit per instrument (docs/spec/data.md §4.25): an instrument with a lot size
//! is bought and counted against the budget in its own unit, and a view without lot sizes
//! runs as before.

mod common;

use common::*;
use qrp_data::{DataPlane, LotSize, add_lot_sizes};
use qrp_dsl::{QualificationReason, Settings, qualify_day};

const ENTRY: &str = "digital_score(s.volume, 0, 5000)";
const NEVER: &str = "s.volume > 5000";
const ETF: &str = "13030";

fn world() -> World {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..w.sessions.len() {
        w.bar(A, k, 10.0, 10.0);
        w.bar(B, k, 20.0, 20.0);
        w.bar(ETF, k, 30.0, 30.0);
    }
    w.classify(A);
    w.classify_as(B, "014");
    w.classify_as(ETF, "014");
    w
}

fn strategy(clause: &str) -> qrp_strategy::Definition {
    let mut d = definition(ENTRY, NEVER, 0.5);
    d.declarations = format!("{IMPORT}{clause}");
    d
}

/// The shares bought per instrument.
fn bought(run: &Run) -> Vec<(String, i64)> {
    let mut out: Vec<(String, i64)> = Vec::new();
    for fill in run.read().fills().unwrap() {
        if fill.quantity <= 0 {
            continue;
        }
        match out.iter_mut().find(|(id, _)| *id == fill.instrument_id) {
            Some((_, shares)) => *shares += fill.quantity,
            None => out.push((fill.instrument_id, fill.quantity)),
        }
    }
    out.sort();
    out
}

fn lot(code: &str, from: &str, shares: Option<u64>) -> LotSize {
    LotSize {
        code: code.to_owned(),
        from: qrp_data::Date::parse(from).unwrap(),
        shares,
    }
}

#[test]
fn an_instrument_with_a_lot_size_is_bought_in_its_unit() {
    let w = world();
    let s = w.sessions.clone();
    let (root, view) = w.open();
    let mut request = request(s[0], s[s.len() - 1], "1500");
    request.holding.max_positions = Some(2);
    let named = strategy(" codes 1302,1303");
    // In lots of 100 the cash buys no lot of either (2,000 and 3,000 a lot).
    let usual = run(&view, &named, &request);
    assert!(bought(&usual).is_empty(), "{:?}", bought(&usual));

    let plane = DataPlane::new(root.path());
    add_lot_sizes(
        &plane,
        &[
            lot("1302", "2024-01-04", Some(10)),
            lot("1303", "2024-01-04", Some(1)),
            // A size that starts after the run's last session is not the run's.
            lot("1303", "2024-07-01", Some(1000)),
        ],
        1,
    )
    .unwrap();
    let view = plane.open_view().unwrap();
    let sized = run(&view, &named, &request);
    let shares = bought(&sized);
    assert_eq!(
        shares.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
        ["JP_1302", "JP_1303"]
    );
    assert_eq!(shares[0].1 % 10, 0, "{shares:?}");
    assert!(shares[0].1 > 0 && shares[1].1 > 0, "{shares:?}");
    // 1303 is bought share by share: not a multiple of the usual unit here.
    assert_ne!(shares[1].1 % 100, 0, "{shares:?}");

    // Taken back to the usual unit, the run is the first one again.
    add_lot_sizes(
        &plane,
        &[
            lot("1302", "2024-01-04", None),
            lot("1303", "2024-01-04", None),
        ],
        2,
    )
    .unwrap();
    let view = plane.open_view().unwrap();
    let back = run(&view, &named, &request);
    assert!(bought(&back).is_empty());
}

#[test]
fn the_budget_rule_counts_a_lot_of_the_instruments_unit() {
    let w = world();
    let day = w.sessions[5];
    let (root, view) = w.open();
    let settings = Settings {
        target_gross_budget_jpy: 500,
        minimum_purchasable_lots: 1,
    };
    let of = |view: &qrp_data::View| {
        qualify_day(view, day, Some(&settings))
            .into_iter()
            .find(|q| q.instrument_id == "JP_1301")
            .unwrap()
    };
    // 100 shares at 10 are 1,000, above the budget of 500.
    let usual = of(&view);
    assert_eq!(usual.reason, QualificationReason::InsufficientGrossBudget);
    assert_eq!(usual.unit, Some(100));
    let plane = DataPlane::new(root.path());
    add_lot_sizes(&plane, &[lot("1301", "2024-01-04", Some(10))], 1).unwrap();
    let view = plane.open_view().unwrap();
    let sized = of(&view);
    assert_eq!(sized.reason, QualificationReason::Qualified);
    assert_eq!(sized.unit, Some(10));
    assert_eq!(sized.required_gross_jpy.as_deref(), Some("100.0"));
}
