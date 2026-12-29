//! Every figure of one Preview reconciles with the others (persona round 6): the summary
//! with the fills, orders, holdings, contributions, the equity curve, the drawdown periods
//! and the calendar-year table, and each fill with the cost formula (quantity-engine.md §4.3,
//! §5). A multi-instrument run across a year boundary with costs and a split.

mod common;

use std::collections::BTreeMap;

use common::*;
use qrp_engine::Costs;
use qrp_strategy::{Filter, OUTCOME_CODES, PAGE_ROWS};

const CODES: [&str; 5] = ["13010", "13020", "13030", "13040", "13050"];
const COMMISSION: f64 = 0.001;
const BPS: f64 = 5.0;

fn close(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance * a.abs().max(b.abs()).max(1.0)
}

/// A deterministic walk per instrument; the volume alternates around 5000 so that Entry
/// (volume ≤ 5000) and Exit (volume > 5000) both happen often. 13030 splits 1:2 on the
/// first session of 2025. Also the opens and the volumes by (instrument id, session).
type ByInstrumentSession = BTreeMap<(String, String), f64>;

fn world() -> (World, ByInstrumentSession, ByInstrumentSession) {
    let mut w = World::new("2024-11-01", "2025-02-28");
    let split = w.sessions.iter().position(|d| d.ymd().0 == 2025).unwrap();
    let mut opens = BTreeMap::new();
    let mut volumes = BTreeMap::new();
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
            opens.insert(
                (format!("JP_{}", &code[..4]), w.sessions[k].to_string()),
                open,
            );
            volumes.insert(
                (format!("JP_{}", &code[..4]), w.sessions[k].to_string()),
                volume,
            );
            w.row(code, k, open, close, Some(volume), Some(factor));
        }
        w.classify(code);
    }
    (w, opens, volumes)
}

#[test]
fn every_figure_of_a_preview_reconciles() {
    let (w, opens, volumes) = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut req = request(s[0], s[s.len() - 1], "1000000");
    req.costs = Costs {
        commission_rate: COMMISSION,
        slippage_bps: BPS,
        withholding_tax: false,
    };
    let run = run(
        &view,
        &definition("digital_score(s.volume, 0, 5000)", "s.volume > 5000", 0.5),
        &req,
    );
    let area = run.read();
    let summary = &run.summary;
    let result = &summary.result;
    let fills = area.fills().unwrap();
    let orders = area.orders().unwrap();
    let curve = area.equity_curve().unwrap();
    let holdings = area.holdings().unwrap();
    let contributions = area.contributions().unwrap();
    let cash0 = 1_000_000.0;
    let slip = BPS / 10_000.0;
    assert!(fills.len() > 20, "the walk trades: {}", fills.len());
    assert!(fills.iter().any(|f| f.quantity < 0));

    // One fill count everywhere.
    let n = fills.len() as u64;
    assert_eq!(summary.counts.fills, n);
    assert_eq!(summary.counts.orders.filled, n);
    assert_eq!(
        summary
            .trade_dates
            .iter()
            .map(|t| t.buys + t.sells)
            .sum::<u64>(),
        n
    );
    assert_eq!(result.years.iter().map(|y| y.fills).sum::<u64>(), n);
    assert_eq!(result.years.len(), 2);

    // Each fill: the open of its session with the slippage, the commission on its value,
    // whole lots, and the order's cash moving by exactly its value and commission.
    for f in &fills {
        let order = orders.iter().find(|o| o.order_id == f.order_id).unwrap();
        assert_eq!(order.status, "FILLED");
        let open = opens[&(f.instrument_id.clone(), f.fill_time[..10].to_owned())];
        let side = if f.quantity > 0 {
            1.0 + slip
        } else {
            1.0 - slip
        };
        assert!(close(f.price, open * side, 1e-12), "{f:?} {open}");
        assert!(close(
            f.cost,
            f.quantity.unsigned_abs() as f64 * f.price * COMMISSION,
            1e-12
        ));
        assert_eq!(f.quantity % 100, 0);
        let (before, after) = (order.cash_before.unwrap(), order.cash_after.unwrap());
        assert!(
            close(
                after - before,
                -(f.quantity as f64) * f.price - f.cost,
                1e-12
            ),
            "{order:?} {f:?}"
        );
        if f.quantity > 0 {
            // The most whole lots the cash buys at open×(1+s)×(1+commission), and the
            // session's volume allows (quantity-engine.md §4.2a: at most the volume).
            let lot = 100.0 * f.price * (1.0 + COMMISSION);
            let volume = volumes[&(f.instrument_id.clone(), f.fill_time[..10].to_owned())];
            let lots = ((before / lot).floor() as i64).min((volume / 100.0).floor() as i64);
            assert_eq!(lots * 100, f.quantity, "{order:?} {f:?}");
        }
    }
    // The screen's slippage (price×s/(1+s) for a buy, price×s/(1−s) for a sell) is the
    // slippage of the formula, |q|×open×s.
    let slippage: f64 = fills
        .iter()
        .map(|f| {
            let value = f.quantity.unsigned_abs() as f64 * f.price;
            if f.quantity > 0 {
                value * slip / (1.0 + slip)
            } else {
                value * slip / (1.0 - slip)
            }
        })
        .sum();
    let formula: f64 = fills
        .iter()
        .map(|f| {
            f.quantity.unsigned_abs() as f64
                * opens[&(f.instrument_id.clone(), f.fill_time[..10].to_owned())]
                * slip
        })
        .sum();
    assert!(
        slippage > 0.0 && close(slippage, formula, 1e-9),
        "{slippage} {formula}"
    );

    // Cash: the initial cash less the fills' values and commissions.
    let cash = cash0
        - fills
            .iter()
            .map(|f| f.quantity as f64 * f.price + f.cost)
            .sum::<f64>();
    assert!(
        close(cash, result.final_cash, 1e-9),
        "{cash} {}",
        result.final_cash
    );

    // Equity: cash plus the holdings at each valuation; the last point is the summary.
    let mut by_day: BTreeMap<&str, f64> = BTreeMap::new();
    for h in &holdings {
        assert!(close(h.market_value, h.quantity as f64 * h.price, 1e-12));
        *by_day.entry(h.as_of.as_str()).or_default() += h.market_value;
    }
    for p in &curve {
        let held = by_day.get(p.as_of.as_str()).copied().unwrap_or(0.0);
        assert!(close(p.equity, p.cash + held, 1e-12), "{p:?} {held}");
    }
    let last = curve.last().unwrap();
    assert_eq!(
        (last.cash, last.equity),
        (result.final_cash, result.final_equity)
    );
    assert_eq!(
        summary.open_positions as usize,
        holdings.iter().filter(|h| h.as_of == last.as_of).count()
    );
    assert!(close(
        result.total_return,
        result.final_equity / cash0 - 1.0,
        1e-12
    ));

    // Contributions: each interval splits its change; the intervals add up to the result.
    let mut total = 0.0;
    for c in &contributions {
        let parts: f64 = c.instruments.iter().map(|i| i.contribution).sum();
        assert!(
            close(parts + c.cash_adjustment, c.total_change, 1e-9),
            "{c:?}"
        );
        total += c.total_change;
    }
    assert!(close(total, result.final_equity - cash0, 1e-9));
    let commission: f64 = contributions
        .iter()
        .flat_map(|c| &c.instruments)
        .map(|i| i.cost)
        .sum();
    assert!(close(commission, fills.iter().map(|f| f.cost).sum(), 1e-9));

    // Years: chained, compounding to the total, each drawdown from its own start.
    let mut start = cash0;
    let mut compounded = 1.0;
    for y in &result.years {
        assert_eq!(y.start_equity, start);
        let points: Vec<_> = curve
            .iter()
            .filter(|p| p.as_of.starts_with(&y.year.to_string()))
            .collect();
        assert_eq!(y.end_equity, points.last().unwrap().equity);
        let (mut peak, mut deepest) = (y.start_equity, 0.0f64);
        for p in &points {
            peak = peak.max(p.equity);
            deepest = deepest.max((peak - p.equity) / peak);
        }
        assert!(close(y.maximum_drawdown, deepest, 1e-12));
        compounded *= 1.0 + y.total_return;
        start = y.end_equity;
    }
    assert!(close(compounded - 1.0, result.total_return, 1e-12));
    assert_eq!(start, result.final_equity);

    // The maximum drawdown is the curve's and the first drawdown period's.
    let (mut peak, mut deepest) = (cash0, 0.0f64);
    for p in &curve {
        peak = peak.max(p.equity);
        deepest = deepest.max((peak - p.equity) / peak);
    }
    assert!(close(result.maximum_drawdown, deepest, 1e-12));
    let first = &result.drawdowns[0];
    assert_eq!(first.depth, result.maximum_drawdown);
    assert_eq!(Some(&first.peak), result.maximum_drawdown_peak.as_ref());
    assert_eq!(Some(&first.trough), result.maximum_drawdown_trough.as_ref());

    let decisions = &summary.decisions;
    assert!(
        decisions.buys.insufficient_cash_at_open > 0,
        "the cash runs out for lower-ranked candidates: {decisions:?}"
    );
    counts_and_totals_reconcile(&run, cash0);

    // A split while held doubled the shares.
    let adjustments = area.share_adjustments().unwrap();
    assert!(!adjustments.is_empty(), "13030 is held over its split");
    for a in adjustments {
        assert_eq!(a.quantity_after, a.quantity_before * 2);
    }
}

/// The decision counts of the summary and the per-instrument totals (persona round 9, P2
/// and P4) agree with the detail tables they summarize: outcome counts with the decisions
/// table, the signals with the fills, and the instruments' contributions with the equity.
fn counts_and_totals_reconcile(run: &Run, cash0: f64) {
    let area = run.read();
    let d = &run.summary.decisions;
    let all = Filter::default();
    assert_eq!(d.total, d.outcomes.values().sum::<u64>());
    assert_eq!(
        d.total as usize,
        area.decisions_page(&all, 0).unwrap().total
    );
    for code in OUTCOME_CODES {
        let filter = Filter {
            outcome: Some(code.to_owned()),
            ..Filter::default()
        };
        assert_eq!(
            d.outcomes.get(code).copied().unwrap_or(0) as usize,
            area.decisions_page(&filter, 0).unwrap().total,
            "{code}"
        );
        assert_ne!(d.outcomes.get(code), Some(&0), "only codes that occurred");
    }
    assert_eq!(
        d.not_qualified.values().sum::<u64>(),
        d.outcomes.get("NOT_QUALIFIED").copied().unwrap_or(0)
    );
    let fills = area.fills().unwrap();
    let bought = fills.iter().filter(|f| f.quantity > 0).count() as u64;
    let b = &d.buys;
    assert_eq!(b.signals, d.outcomes.get("CANDIDATE").copied().unwrap_or(0));
    assert_eq!(
        b.signals,
        b.filled
            + b.insufficient_cash_at_open
            + b.no_open_price
            + b.limit_day_unfilled
            + b.insufficient_volume
            + b.cancelled
            + b.pending
    );
    assert_eq!(b.filled, bought);
    let s = &d.sells;
    assert_eq!(s.signals, s.filled + s.cancelled + s.pending);
    assert_eq!(s.filled, fills.len() as u64 - bought);

    // Instruments: every page, largest contribution first; they add up to the result.
    let first = area.instruments_page(&all, 0).unwrap();
    let pages = first.page.total.div_ceil(PAGE_ROWS);
    let rows: Vec<_> = (0..pages)
        .flat_map(|p| area.instruments_page(&all, p).unwrap().page.rows)
        .collect();
    assert_eq!(rows.len(), first.page.total);
    assert!(
        rows.windows(2)
            .all(|w| w[0].contribution >= w[1].contribution)
    );
    let result = &run.summary.result;
    let change = result.final_equity - cash0;
    let parts: f64 = rows.iter().map(|r| r.contribution).sum();
    assert!(close(first.total_change, change, 1e-9));
    assert!(close(parts + first.cash_adjustment, change, 1e-9));
    // Without dividends or fractional conversions, nothing is left to the cash.
    assert!(
        first.cash_adjustment.abs() < 1e-6,
        "{}",
        first.cash_adjustment
    );
    assert!(close(parts, change, 1e-9), "{parts} {change}");
    assert_eq!(
        rows.iter().map(|r| r.buys + r.sells).sum::<u64>(),
        fills.len() as u64
    );
    assert!(close(
        rows.iter().map(|r| r.cost).sum(),
        fills.iter().map(|f| f.cost).sum(),
        1e-9
    ));
    let held = area.holdings().unwrap();
    let last = held.last().map(|h| h.as_of.clone()).unwrap_or_default();
    for r in &rows {
        let at_end = held
            .iter()
            .find(|h| h.as_of == last && h.instrument_id == r.instrument_id)
            .map_or(0.0, |h| h.quantity as f64);
        assert_eq!(r.quantity_after, at_end, "{r:?}");
    }
    // One instrument and a day range are filters of the same table.
    let one = Filter {
        instrument_id: Some(rows[0].instrument_id.clone()),
        ..Filter::default()
    };
    let only = area.instruments_page(&one, 0).unwrap();
    assert_eq!(only.page.rows, vec![rows[0].clone()]);
    assert!(close(only.total_change, change, 1e-9));
}

/// A budget below some instruments' lot leaves NOT_QUALIFIED rows, counted by reason.
#[test]
fn decision_counts_carry_the_qualification_reasons() {
    let (w, _, _) = world();
    let s = w.sessions.clone();
    let (_root, view) = w.open();
    let mut req = request(s[0], s[s.len() - 1], "1000000");
    req.settings.target_gross_budget_jpy = 50_000;
    let run = run(
        &view,
        &definition("digital_score(s.volume, 0, 5000)", "s.volume > 5000", 0.5),
        &req,
    );
    let d = &run.summary.decisions;
    assert!(d.not_qualified["INSUFFICIENT_GROSS_BUDGET"] > 0, "{d:?}");
    counts_and_totals_reconcile(&run, 1_000_000.0);
}
