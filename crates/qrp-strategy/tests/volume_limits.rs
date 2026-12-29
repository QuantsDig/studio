//! The Preview records how the session's volume bounded each BUY (quantity-engine.md §4.2a):
//! the shares wanted before the bound, the volume and the shares filled. Facts only.

mod common;

use common::*;
use qrp_strategy::Filter;

const ENTRY: &str = "digital_score(s.close, 0, 5000)";
const NEVER: &str = "s.volume > 1000000000";
const C: &str = "13030";

#[test]
fn each_buy_with_a_volume_records_what_the_volume_did_to_it() {
    let mut w = World::new("2024-06-03", "2024-06-14");
    for k in 0..w.sessions.len() {
        // A's volume allows 2 lots, B's none, C's more than the cash buys.
        w.ohlcv(A, k, (10.0, 10.0, 10.0, 10.0), 250.0);
        w.ohlcv(B, k, (10.0, 10.0, 10.0, 10.0), 50.0);
        w.ohlcv(C, k, (10.0, 10.0, 10.0, 10.0), 1.0e9);
    }
    for code in [A, B, C] {
        w.classify_in(code, "0111");
    }
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut request = request(s[0], s[s.len() - 1], "10000000");
    request.holding.max_positions = Some(3);
    // A run that does not ask for the records writes none (and does not do the work).
    let plain = run(&view, &definition(ENTRY, NEVER, 0.5), &request);
    assert!(
        plain
            .read()
            .volume_limits_page(&Filter::default(), 0)
            .unwrap()
            .is_none()
    );
    request.record_volume = true;
    let done = run(&view, &definition(ENTRY, NEVER, 0.5), &request);
    let area = done.read();

    let page = area
        .volume_limits_page(&Filter::default(), 0)
        .unwrap()
        .expect("recorded");
    assert!(page.total > 0);
    let by = |id: &str| {
        page.rows
            .iter()
            .filter(|r| r.instrument_id == id)
            .collect::<Vec<_>>()
    };
    let a = by("JP_1301");
    assert_eq!(a.len(), 1, "{a:?}");
    assert_eq!((a[0].quantity_filled, a[0].session_volume), (200, 250.0));
    assert!(a[0].quantity_before > a[0].quantity_filled);
    assert_eq!(a[0].unit, 100);
    // The recorded price is the fill's; a released BUY has none.
    let fills_a = area.fills().unwrap();
    let fill_a = fills_a
        .iter()
        .find(|f| f.instrument_id == "JP_1301" && f.quantity > 0)
        .unwrap();
    assert_eq!(a[0].fill_price, Some(fill_a.price));
    // The shares the fill bought are the recorded ones.
    let fills = area.fills().unwrap();
    let bought = |id: &str| -> i64 {
        fills
            .iter()
            .filter(|f| f.instrument_id == id && f.quantity > 0)
            .map(|f| f.quantity)
            .sum()
    };
    assert_eq!(bought("JP_1301"), 200);
    // B's volume allows no lot: released, never bought.
    let b = by("JP_1302");
    assert!(!b.is_empty());
    assert!(
        b.iter()
            .all(|r| r.quantity_filled == 0 && r.quantity_before > 0)
    );
    assert_eq!(bought("JP_1302"), 0);
    // C is not bounded: what it wanted is what it bought.
    let c = by("JP_1303");
    assert_eq!(c[0].quantity_before, c[0].quantity_filled);
    assert_eq!(bought("JP_1303"), c[0].quantity_filled as i64);
    // The counts of the decisions agree with the rows.
    let summary = &done.summary;
    let released = page.rows.iter().filter(|r| r.quantity_filled == 0).count() as u64;
    assert_eq!(summary.decisions.buys.insufficient_volume, released);
    assert_eq!(
        summary.decisions.volume_capped,
        page.rows
            .iter()
            .filter(|r| r.quantity_filled > 0 && r.quantity_filled < r.quantity_before)
            .count() as u64
    );
    // A day range and an instrument narrow the page.
    let one = Filter {
        instrument_id: Some("JP_1301".into()),
        ..Filter::default()
    };
    assert_eq!(
        area.volume_limits_page(&one, 0).unwrap().unwrap().total,
        a.len()
    );
}
