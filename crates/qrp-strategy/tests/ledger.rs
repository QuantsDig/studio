//! The ledger invariant (A9 の 5③, `PreviewArea::rebuild_ledger`): the daily cash and shares
//! rebuilt from the fills, the share conversions and the delisting settlements equal the
//! engine's valuations; a ledger that was altered is told apart.

mod common;

use std::fs;
use std::path::Path;

use common::*;
use qrp_engine::Costs;
use qrp_strategy::{LedgerReport, PreviewArea};

const CODES: [&str; 5] = ["13010", "13020", "13030", "13040", "13050"];
const ENTRY: &str = "digital_score(s.volume, 0, 5000)";
const EXIT: &str = "s.volume > 5000";

/// The tolerance of these tests for a figure of a few million yen summed over hundreds of
/// records (the engine counts in decimals, the area stores doubles).
const TOLERANCE: f64 = 1e-6;

fn assert_rebuilt(report: &LedgerReport) {
    assert!(report.holdings_checked);
    assert_eq!(report.mismatch_count, 0, "{:?}", report.mismatches);
    for (name, d) in [
        ("cash", &report.cash),
        ("equity", &report.equity),
        ("market value", &report.market_value),
        ("final cash", &report.final_cash),
    ] {
        assert!(
            d.as_of.is_some() && d.difference.abs() <= TOLERANCE,
            "{name}: {d:?}"
        );
    }
}

/// Five instruments walking for four months across a year boundary; 13030 splits 1:2 on the
/// first session of 2025. The volume alternates around 5000 so that Entry and Exit both fire.
fn crowded() -> World {
    let mut w = World::new("2024-11-01", "2025-02-28");
    let split = w.sessions.iter().position(|d| d.ymd().0 == 2025).unwrap();
    let mut seed: u64 = 6;
    let mut next = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as f64 / (1u64 << 31) as f64
    };
    for (n, code) in CODES.iter().enumerate() {
        let mut price = 200.0 + 150.0 * n as f64;
        for k in 0..w.sessions.len() {
            let mut factor = 1.0;
            if *code == "13030" && k == split {
                price /= 2.0;
                factor = 0.5;
            }
            let open = (price * (1.0 + (next() - 0.5) * 0.02) * 10.0).round() / 10.0;
            price *= 1.0 + (next() - 0.5) * 0.06;
            let close = (price * 10.0).round() / 10.0;
            let volume = if next() < 0.6 { 1000.0 } else { 9000.0 };
            w.row(code, k, open, close, Some(volume), Some(factor));
        }
        w.classify(code);
    }
    w
}

#[test]
fn a_multi_instrument_run_with_costs_tax_and_a_split_is_rebuilt_from_its_ledger() {
    let w = crowded();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut req = request(s[0], s[s.len() - 1], "1000000");
    req.costs = Costs {
        commission_rate: 0.001,
        slippage_bps: 5.0,
        withholding_tax: true,
    };
    let run = run(&view, &definition(ENTRY, EXIT, 0.5), &req);
    let area = run.read();
    let report = area.rebuild_ledger().unwrap();
    assert_rebuilt(&report);
    assert_eq!(
        report.valuations as usize,
        area.equity_curve().unwrap().len()
    );
    assert_eq!(report.fills as usize, area.fills().unwrap().len());
    assert!(report.fills > 20, "the walk trades: {}", report.fills);
    assert_eq!(
        report.conversions as usize,
        area.share_adjustments().unwrap().len()
    );
    assert!(report.conversions >= 1, "the split converted a holding");
    let taxed = area
        .fills()
        .unwrap()
        .iter()
        .filter(|f| f.tax != 0.0)
        .count();
    assert!(taxed > 0, "tax was withheld or refunded on some fills");
}

#[test]
fn a_fraction_paid_in_cash_and_its_tax_are_in_the_rebuilt_cash() {
    // 100 shares bought at 10, the last close 20; 1:1000 leaves 0.1 new share, paid 2,000 yen,
    // of which 203 yen is withheld (the same run as preview.rs).
    let mut w = World::new("2024-06-03", "2024-06-28");
    w.bar(A, 0, 10.0, 10.0);
    w.bar(A, 1, 10.0, 20.0);
    w.row(A, 2, 20_000.0, 20_000.0, Some(1000.0), Some(1000.0));
    w.bar(A, 3, 20_000.0, 20_000.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut req = request(s[0], s[3], "1000");
    req.costs.withholding_tax = true;
    let run = run(&view, &definition(ENTRY, EXIT, 0.5), &req);
    let report = run.read().rebuild_ledger().unwrap();
    assert_rebuilt(&report);
    assert_eq!(report.conversions, 1);
    assert_eq!(report.final_cash.rebuilt, 2000.0 - 203.0);
}

#[test]
fn a_delisting_settlement_is_in_the_rebuilt_cash_and_closes_the_shares() {
    // The holding the notice could not sell is cashed in on the delisting day (delisting.rs).
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..3 {
        w.bar(A, k, 10.0, 10.0);
    }
    w.classify(A);
    for k in 0..w.sessions.len() {
        w.bar(B, k, 1.0, 1.0);
    }
    let s = w.sessions.clone();
    w.delisting_decided("1301", s[1], s[6]);
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(ENTRY, EXIT, 0.5),
        &request(s[0], s[9], "10000"),
    );
    assert_eq!(run.summary.settlements.len(), 1);
    let report = run.read().rebuild_ledger().unwrap();
    assert_rebuilt(&report);
    assert_eq!(report.settlements, 1);
    assert_eq!(report.final_cash.rebuilt, 10000.0);
}

/// A copy of the area's ledger files, which `edit` may change.
fn altered(area: &Path, edit: impl FnOnce(&Path)) -> tempfile::TempDir {
    let copy = tempfile::tempdir().unwrap();
    for entry in fs::read_dir(area).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            fs::copy(entry.path(), copy.path().join(entry.file_name())).unwrap();
        }
    }
    edit(copy.path());
    copy
}

#[test]
fn an_altered_ledger_shows_in_the_cash_and_in_the_shares() {
    let w = crowded();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(ENTRY, EXIT, 0.5),
        &request(s[0], s[s.len() - 1], "1000000"),
    );
    let original = run.read().rebuild_ledger().unwrap();
    assert_rebuilt(&original);

    // One fill's price changed: the cash no longer matches from that fill on; the shares do.
    let copy = altered(run.area.path(), |dir| {
        let path = dir.join("fills.ndjson");
        let text = fs::read_to_string(&path).unwrap();
        let (first, rest) = text.split_once('\n').unwrap();
        let mut row: serde_json::Value = serde_json::from_str(first).unwrap();
        row["price"] = (row["price"].as_f64().unwrap() + 1.0).into();
        fs::write(&path, format!("{row}\n{rest}")).unwrap();
    });
    let report = PreviewArea::open(copy.path())
        .unwrap()
        .rebuild_ledger()
        .unwrap();
    assert!(report.cash.difference.abs() > 1.0, "{:?}", report.cash);
    assert_eq!(report.mismatch_count, 0);

    // One fill's quantity changed: the shares of that instrument differ from then on.
    let copy = altered(run.area.path(), |dir| {
        let path = dir.join("fills.ndjson");
        let text = fs::read_to_string(&path).unwrap();
        let (first, rest) = text.split_once('\n').unwrap();
        let mut row: serde_json::Value = serde_json::from_str(first).unwrap();
        row["quantity"] = (row["quantity"].as_i64().unwrap() + 100).into();
        fs::write(&path, format!("{row}\n{rest}")).unwrap();
    });
    let report = PreviewArea::open(copy.path())
        .unwrap()
        .rebuild_ledger()
        .unwrap();
    assert!(report.mismatch_count > 0);
    assert_eq!(
        report.mismatches[0].rebuilt - report.mismatches[0].recorded,
        100
    );
}

#[test]
fn without_the_holdings_file_only_the_cash_is_compared() {
    let w = crowded();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(ENTRY, EXIT, 0.5),
        &request(s[0], s[s.len() - 1], "1000000"),
    );
    let copy = altered(run.area.path(), |dir| {
        fs::remove_file(dir.join("holdings.ndjson")).unwrap();
    });
    let report = PreviewArea::open(copy.path())
        .unwrap()
        .rebuild_ledger()
        .unwrap();
    assert!(!report.holdings_checked);
    assert!(report.cash.difference.abs() <= TOLERANCE);
    assert_eq!(report.equity.as_of, None);
}

/// The book of the curve: the cash plus the acquisition cost of what is held, which a split or a
/// consolidation does not change (only the trades and the cash in lieu do).
#[test]
fn the_book_does_not_move_on_a_split_and_is_the_cash_when_nothing_is_held() {
    let w = crowded();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut req = request(s[0], s[s.len() - 1], "1000000");
    req.costs = Costs {
        commission_rate: 0.001,
        slippage_bps: 5.0,
        withholding_tax: true,
    };
    let run = run(&view, &definition(ENTRY, EXIT, 0.5), &req);
    let area = run.read();
    let curve = area.equity_curve_with_book().unwrap();
    let plain = area.equity_curve().unwrap();
    assert_eq!(curve.len(), plain.len());
    for (a, b) in curve.iter().zip(&plain) {
        assert_eq!((&a.as_of, a.cash, a.equity), (&b.as_of, b.cash, b.equity));
    }
    let fills = area.fills().unwrap();
    let conversions = area.share_adjustments().unwrap();
    assert!(!conversions.is_empty(), "the split converted a holding");
    for pair in curve.windows(2) {
        let (before, now) = (&pair[0], &pair[1]);
        let traded = fills
            .iter()
            .any(|f| f.fill_time > before.as_of && f.fill_time <= now.as_of);
        let converted = conversions
            .iter()
            .any(|c| c.effective_time > before.as_of && c.effective_time <= now.as_of);
        if !traded && converted {
            // Shares changed by the split, nothing was bought or sold: the book is what it was
            // (the cash is, too; the market value is carried over by the new price).
            let (b0, b1) = (before.book.unwrap(), now.book.unwrap());
            assert!(
                (b1 - b0).abs() <= TOLERANCE * b0.abs().max(1.0),
                "{}: {b0} -> {b1}",
                now.as_of
            );
        }
        if !traded && !converted {
            let (b0, b1) = (before.book.unwrap(), now.book.unwrap());
            assert!(
                (b1 - b0).abs() <= TOLERANCE * b0.abs().max(1.0),
                "{}",
                now.as_of
            );
        }
    }
    // The book is cash plus cost, not the equity: a rising holding has equity above it.
    assert!(
        curve
            .iter()
            .any(|p| (p.equity - p.book.unwrap()).abs() > 1.0),
        "some valuation has a gain or a loss that the book leaves out"
    );
}

#[test]
fn the_book_drops_the_cost_of_a_fraction_and_of_a_settled_holding() {
    // 100 shares bought at 10 (cost 1,000); 1:1000 leaves 0.1 new share, paid in cash, so
    // the book is the cash once the conversion is booked.
    let mut w = World::new("2024-06-03", "2024-06-28");
    w.bar(A, 0, 10.0, 10.0);
    w.bar(A, 1, 10.0, 20.0);
    w.row(A, 2, 20_000.0, 20_000.0, Some(1000.0), Some(1000.0));
    w.bar(A, 3, 20_000.0, 20_000.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let req = request(s[0], s[3], "1000");
    let run = run(&view, &definition(ENTRY, EXIT, 0.5), &req);
    let curve = run.read().equity_curve_with_book().unwrap();
    let held = curve
        .iter()
        .find(|p| (p.equity - p.cash).abs() > 1.0)
        .expect("a day with the shares held");
    assert!(
        (held.book.unwrap() - (held.cash + 1000.0)).abs() <= 1e-6,
        "{held:?}"
    );
    let last = curve.last().unwrap();
    assert_eq!(last.book, Some(last.cash), "{last:?}");
}

#[test]
fn a_split_with_no_trade_leaves_the_book_where_it_was() {
    // 100 shares bought at 10 and held through a 1:2 split (200 shares, the price halves): the
    // cost stays 1,000, so the book stays the cash plus 1,000 while the shares double.
    let mut w = World::new("2024-06-03", "2024-06-28");
    w.bar(A, 0, 10.0, 10.0);
    w.bar(A, 1, 10.0, 20.0);
    w.row(A, 2, 10.0, 10.0, Some(1000.0), Some(0.5));
    w.bar(A, 3, 10.0, 10.0);
    w.bar(A, 4, 10.0, 10.0);
    w.classify(A);
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let run = run(
        &view,
        &definition(ENTRY, EXIT, 0.5),
        &request(s[0], s[4], "1000"),
    );
    let area = run.read();
    assert_eq!(area.share_adjustments().unwrap().len(), 1, "one split");
    let curve = area.equity_curve_with_book().unwrap();
    let held: Vec<_> = curve
        .iter()
        .filter(|p| (p.equity - p.cash).abs() > 1.0)
        .collect();
    assert!(
        held.len() >= 3,
        "held before and after the split: {curve:?}"
    );
    for p in held {
        assert!((p.book.unwrap() - (p.cash + 1000.0)).abs() <= 1e-6, "{p:?}");
    }
}
