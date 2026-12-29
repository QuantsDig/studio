//! A consolidation that leaves a position without a whole share (100 shares through 1:1000)
//! closes it out for the cash of the fraction (quantity-engine.md 4.5). The three paths that
//! follow it give the same E to the bit: the `instruments` direct path, its engine path (with
//! `settings`) and the Preview's round trip, with and without costs.
//!
//! The paths agree when they buy the same shares. The engine path of `instruments` does not
//! size by the budget it is given (qql.md 2.8: one buy is 10^9 yen, so the day's volume caps
//! it), so the world has a volume of 100: the shares bought are 100 on every path. With a
//! volume of 1,200 the engine path buys 1,200 shares, 1 share is left after the conversion and
//! E is another trade's (旧Issue 1699's neighbour, not a difference of the conversion).
//!
//! The data is synthetic: prices near 1,000 yen, a 1:1000 consolidation on the session after
//! the buy, a second instrument whose volume never signals, so that it never trades.

use qrp_data::{DataPlane, Date};
use qrp_dsl::Settings;
use qrp_engine::{BuyHold, Costs, Decimal, Sizing};
use qrp_qql::QqlError;
use qrp_qql::instruments::{compile, run};
use qrp_qql::portfolio::Resolved;
use qrp_strategy::script::{lift, lower};
use qrp_strategy::{Definition, PreviewArea, PreviewRequest, Threshold, preview};
use serde_json::{Value, json};
use tempfile::TempDir;

/// The consolidation's session (the 14th, counting from the first session 0).
const CONVERSION: usize = 13;
/// The session whose volume is high: the decision day, so that the buy is at the next open.
const SIGNAL: usize = 10;

fn day(text: &str) -> Date {
    Date::parse(text).unwrap()
}

fn is_session(d: Date) -> bool {
    (d.0 + 3).rem_euclid(7) < 5
}

fn sessions() -> Vec<Date> {
    let mut out = Vec::new();
    let mut d = day("2024-01-01");
    while d <= day("2024-04-30") {
        if is_session(d) {
            out.push(d);
        }
        d = d.next();
    }
    out
}

/// One instrument's bars: O H L C Vo AdjFactor. Prices 1,000-ish before the conversion and
/// 1,000 times that after it.
fn bars(volume: f64, signal: bool) -> Vec<[f64; 6]> {
    (0..100usize)
        .map(|t| {
            let scale = if t >= CONVERSION { 1000.0 } else { 1.0 };
            let x = (1000.0 + (t as f64 * 0.7).sin() * 6.0 - t as f64 * 0.3) * scale;
            [
                x + 1.0,
                x + 4.0,
                x - 2.0,
                x + 2.0,
                if signal && t == SIGNAL {
                    2000.0
                } else {
                    volume
                },
                if t == CONVERSION { 1000.0 } else { 1.0 },
            ]
        })
        .collect()
}

fn world(volume: f64) -> TempDir {
    let ss = sessions();
    let (mut rows, mut master) = (Vec::new(), Vec::new());
    for (code, scale) in [("13010", 1.0), ("13020", 1.5)] {
        for (date, b) in ss.iter().zip(bars(volume, code == "13010")) {
            rows.push(json!({
                "Date": date.to_string(), "Code": code,
                "O": b[0] * scale, "H": b[1] * scale, "L": b[2] * scale, "C": b[3] * scale,
                "Vo": b[4], "AdjFactor": b[5],
            }));
            master.push(json!({
                "Date": date.to_string(), "Code": code, "CoName": "x", "S33": "0050",
                "S33Nm": "x", "Mkt": "0111", "ProdCat": "011",
            }));
        }
    }
    let calendar: Vec<Value> = {
        let mut out = Vec::new();
        let mut d = day("2024-01-01");
        while d <= day("2024-04-30") {
            out.push(
                json!({"Date": d.to_string(), "HolDiv": if is_session(d) { "1" } else { "0" }}),
            );
            d = d.next();
        }
        out
    };
    let root = tempfile::tempdir().unwrap();
    let plane = DataPlane::new(root.path());
    let mut ingest = plane.ingest().unwrap();
    ingest
        .add_calendar(
            json!({"data": calendar}).to_string().as_bytes(),
            day("2024-01-01"),
            day("2024-04-30"),
        )
        .unwrap();
    ingest
        .add_daily_bars(json!({"data": rows}).to_string().as_bytes())
        .unwrap();
    ingest
        .add_master(json!({"data": master}).to_string().as_bytes())
        .unwrap();
    ingest.publish().unwrap();
    root
}

fn definition() -> Definition {
    Definition {
        chart_reads: Vec::new(),
        exit_held: Some("position.bars_held >= 6".into()),
        selection: None,
        exit_signal: None,
        exit_threshold: None,
        declarations: "import primary jquants.equity.daily as s".into(),
        filter: None,
        entry: "linear_score(s.volume, 1000, 2000)".into(),
        exit: String::new(),
        exit1: None,
        entry_threshold: Threshold::Value(0.5),
        exit1_ratio: None,
        exit_more_ratios: Vec::new(),
    }
}

/// `instruments` over the sessions 5 to 50, on the direct path or (with `settings`) the
/// engine's.
fn instruments_e(
    root: &TempDir,
    settings: Option<Value>,
    (commission, slippage): (f64, f64),
) -> f64 {
    let ss = sessions();
    let mut q = json!({
        "kind": "instruments", "strategy": {"id": "s", "version": 1},
        "period": {"from": ss[5].to_string(), "to": ss[50].to_string()},
        "commission_rate": commission, "slippage_bps": slippage, "top": 100,
    });
    if let Some(settings) = settings {
        q["settings"] = settings;
    }
    let script = lift(&definition());
    let lowered = lower(&script).unwrap();
    let resolved = |_: &Value| -> Result<Resolved, QqlError> {
        Ok(Resolved {
            source: json!({"script": script.clone()}),
            definition: lowered.definition(),
        })
    };
    let instruments = compile(&q, &resolved).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let mut view = DataPlane::new(root.path()).open_view().unwrap();
    let answer = run(&mut view, &instruments, &scratch.path().join("run")).unwrap();
    assert_eq!(answer["trades"]["total"], 1, "{answer}");
    ["worst", "best"]
        .iter()
        .flat_map(|k| answer[k].as_array().into_iter().flatten())
        .find(|c| c["instrument_id"] == "JP_1301")
        .and_then(|c| c["e"].as_f64())
        .expect("the traded instrument has an E")
}

/// The Preview's round trip of the instrument: what it was paid (the sales and the cash of the
/// fraction) over what it cost, and the shares it bought and was left with.
fn preview_e(root: &TempDir, (commission, slippage): (f64, f64)) -> (f64, i64, u64) {
    let ss = sessions();
    let view = DataPlane::new(root.path()).open_view().unwrap();
    let request = PreviewRequest {
        holding: Default::default(),
        from: ss[5],
        to: ss[50],
        initial_cash: "150000".parse::<Decimal>().unwrap(),
        costs: Costs {
            commission_rate: commission,
            slippage_bps: slippage,
            withholding_tax: false,
        },
        settings: Settings {
            target_gross_budget_jpy: 150_000,
            minimum_purchasable_lots: 1,
        },
        sizing: Sizing::AtDecision(BuyHold::UpperLimit),
        provider: qrp_strategy::providers::Provider::Rate,
        record_volume: false,
    };
    let area = tempfile::tempdir().unwrap();
    preview(&view, &definition(), &[], &request, area.path(), |_| {
        std::ops::ControlFlow::Continue(())
    })
    .unwrap_or_else(|e| panic!("{e}"));
    let read = PreviewArea::open(area.path()).unwrap();
    let (fills, adjustments) = (read.fills().unwrap(), read.share_adjustments().unwrap());
    assert_eq!(fills.len(), 1, "one buy and no sale: {fills:?}");
    let cost: f64 = fills
        .iter()
        .map(|f| f.quantity as f64 * f.price + f.cost)
        .sum();
    let paid: f64 = adjustments.iter().map(|a| a.cash_in_lieu - a.tax).sum();
    (
        paid / cost,
        fills[0].quantity,
        adjustments.last().map_or(u64::MAX, |a| a.quantity_after),
    )
}

#[test]
fn a_conversion_that_leaves_no_share_gives_the_same_e_on_the_three_paths() {
    let root = world(100.0);
    let settings = json!({"target_gross_budget_jpy": 150_000, "minimum_purchasable_lots": 1});
    for costs in [(0.0, 10.0), (0.001, 10.0), (0.001, 0.0), (0.0, 0.0)] {
        let (preview, bought, left) = preview_e(&root, costs);
        // 100 shares through 1:1000 are a tenth of a share: none left, the fraction paid.
        assert_eq!((bought, left), (100, 0), "{costs:?}");
        let direct = instruments_e(&root, None, costs);
        let engine = instruments_e(&root, Some(settings.clone()), costs);
        for (name, e) in [("direct", direct), ("engine", engine)] {
            assert!(
                ((e - preview) / preview).abs() < 1e-12,
                "{costs:?}: {name} {e} against the Preview's {preview}"
            );
        }
    }
}
