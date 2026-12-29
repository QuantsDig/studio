//! A first-stage SELL that cannot fill on a limit-stuck day (quantity-engine.md 4.2a), in the
//! Preview and in a Paper Trading: the computation keeps the shares, and decides again the
//! next day. No BUY of the same instrument is decided on the day of the SELL (4.5: the first
//! stage comes before a BUY), so the computation never holds "the SELL not done and the BUY
//! done" of one decision. A bound operation's ledger can (docs/spec/known-limits.md R36).

mod common;

use common::*;
use qrp_strategy::{PreviewArea, SettingsRecord, TradingDefinition, TradingStore, advance};
use serde_json::Map;

const ENTRY: &str = "digital_score(s.close, 0, 100000)";
const EXIT: &str = "s.close < 0";
const EXIT1: &str = "s.volume > 5000";

/// Rising closes (the bars have a range); a volume spike on session 3 (the first stage is decided there); session 4
/// is one line at the lower limit of session 3's close (1,300 in the 1,000–1,500 band of 300).
fn world() -> World {
    let mut w = World::new("2024-06-03", "2024-06-28");
    for k in 0..=7 {
        let close = 1000.0 + k as f64 * 100.0;
        let volume = if k == 3 { 9000.0 } else { 1000.0 };
        if k == 4 {
            w.ohlcv(A, k, (1000.0, 1000.0, 1000.0, 1000.0), 1000.0);
        } else {
            let (o, h, l) = (close - 10.0, close + 20.0, close - 20.0);
            w.ohlcv(A, k, (o, h, l, close), volume);
        }
    }
    w.classify(A);
    w
}

fn strategy() -> qrp_strategy::Definition {
    let mut d = definition(ENTRY, EXIT, 0.5);
    d.exit1 = Some(EXIT1.into());
    d.exit1_ratio = Some(0.5);
    d
}

#[test]
fn a_first_stage_sell_stuck_at_the_lower_limit_leaves_the_shares_and_buys_nothing_that_day() {
    let w = world();
    let (first, last) = (w.sessions[0], w.sessions[7]);
    let (_data, view) = w.open();
    // The request of a Paper Trading: its sizing decides on the day before (the limit rule
    // needs the day's reference price; the test sizing has none).
    let mut paper_request = request(first, last, "20000000");
    paper_request.sizing = qrp_strategy::providers::TACHIBANA;
    let preview = run(&view, &strategy(), &paper_request);
    let area = preview.read();
    let orders = area.orders().unwrap();
    // The SELL decided on session 3 (2024-06-06) is not filled on session 4; the decision day
    // has no BUY (the first stage comes before a BUY).
    let decided: Vec<_> = orders
        .iter()
        .filter(|o| o.decision_time.starts_with("2024-06-06"))
        .collect();
    assert_eq!(decided.len(), 1, "{decided:?}");
    assert_eq!(
        (
            decided[0].direction.as_str(),
            decided[0].reason.as_str(),
            decided[0].status.as_str()
        ),
        ("SELL", "EXIT_STAGE1", "CANCELLED")
    );
    let fills = area.fills().unwrap();
    assert!(
        fills.iter().all(|f| f.quantity > 0),
        "no SELL fills: {fills:?}"
    );
    assert!(fills.iter().all(|f| !f.fill_time.starts_with("2024-06-07")));
    // Every share bought is still held at the end; the next day decides afresh (BUY again).
    let bought: i64 = fills.iter().map(|f| f.quantity).sum();
    assert_eq!(preview.summary.open_holdings[0].quantity as i64, bought);
    assert!(
        orders
            .iter()
            .any(|o| o.decision_time.starts_with("2024-06-07") && o.direction == "BUY")
    );

    // The Paper Trading of the same Strategy ends with the same orders and fills.
    let root = tempfile::tempdir().unwrap();
    let saved = qrp_strategy::StrategyStore::new(root.path())
        .save(
            None,
            "段つきの売り",
            &qrp_strategy::script::lift(&strategy()),
            "2024-06-01T00:00:00Z",
        )
        .unwrap();
    let trading = TradingStore::new(root.path())
        .create(|id| TradingDefinition {
            trading_id: id.to_owned(),
            strategy_id: saved.strategy_id.clone(),
            version: saved.version,
            parameters: Map::new(),
            from: "2024-06-03".into(),
            initial_cash: "20000000".into(),
            commission_rate: 0.0,
            slippage_bps: 0.0,
            provider: Default::default(),
            settings: SettingsRecord {
                target_gross_budget_jpy: 10_000_000,
                minimum_purchasable_lots: 1,
                withholding_tax: false,
                budget_follows_cash: false,
                max_positions: None,
                add_buy: None,
                reserve_ratio: None,
                position_budget: None,
                account_spec: None,
            },
            created_at: "2024-06-01T00:00:00Z".into(),
        })
        .unwrap();
    advance(
        &view,
        root.path(),
        &trading.trading_id,
        "build-1",
        "2024-06-14T10:00:00Z",
    )
    .unwrap();
    let paper =
        PreviewArea::open(&TradingStore::new(root.path()).area(&trading.trading_id)).unwrap();
    assert_eq!(paper.fills().unwrap(), fills);
    assert_eq!(paper.orders().unwrap(), orders);
}
