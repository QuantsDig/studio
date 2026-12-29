//! The shares a bound operation's ledger holds across a split and a consolidation: the ledger
//! stores fills and never rewrites them; the proposals, the shortfall and the comparison with
//! the account read them converted by the `adjustment_factor` rows of the Data Plane (a day
//! with no price row included), as the computation converts its own ([`ShareConversion`]).

mod common;

use common::*;
use qrp_strategy::{
    AccountKind, AddBuyRule, BoundNote, BoundSide, LedgerConversions, LedgerFill, LedgerKind,
    LedgerRow, OperationAccount, OperationDefinition, OperationStore, SettingsRecord,
    advance_operation,
};
use serde_json::Map;

const VOLUME_ENTRY: &str = "digital_score(s.volume, 0, 5000)";
const VOLUME_EXIT: &str = "s.volume > 5000";

const SETTINGS: SettingsRecord = SettingsRecord {
    target_gross_budget_jpy: 10_000_000,
    minimum_purchasable_lots: 1,
    withholding_tax: false,
    budget_follows_cash: false,
    max_positions: None,
    add_buy: None,
    reserve_ratio: None,
    position_budget: None,
    account_spec: None,
};

const DATES: [&str; 8] = [
    "2024-06-03",
    "2024-06-04",
    "2024-06-05",
    "2024-06-06",
    "2024-06-07",
    "2024-06-10",
    "2024-06-11",
    "2024-06-12",
];

/// A bound operation and the person's side of it.
struct Bench {
    root: tempfile::TempDir,
    id: String,
}

impl Bench {
    fn new() -> Bench {
        let root = tempfile::tempdir().unwrap();
        let saved = qrp_strategy::StrategyStore::new(root.path())
            .save(
                None,
                "出来高で売買",
                &qrp_strategy::script::lift(&definition(VOLUME_ENTRY, VOLUME_EXIT, 0.5)),
                "2024-06-01T00:00:00Z",
            )
            .unwrap();
        let operation = OperationStore::new(root.path())
            .create(|id| OperationDefinition {
                operation_id: id.to_owned(),
                name: None,
                strategy_id: saved.strategy_id.clone(),
                version: saved.version,
                parameters: Map::new(),
                from: "2024-06-03".into(),
                account: OperationAccount {
                    kind: AccountKind::Bound,
                    account_id: Some("a1".into()),
                    initial_cash: "4000000".into(),
                },
                commission_rate: 0.0,
                slippage_bps: 0.0,
                provider: Default::default(),
                settings: SETTINGS.with_holding(Some(AddBuyRule::Forbid), None),
                budget_jpy: "4000000".into(),
                reinvest: true,
                priority: 1,
                created_at: "2024-06-01T00:00:00Z".into(),
            })
            .unwrap();
        Bench {
            root,
            id: operation.operation_id,
        }
    }

    fn store(&self) -> OperationStore {
        OperationStore::new(self.root.path())
    }

    /// The night of session `k`: the operation is advanced with the data given.
    fn night(&self, k: usize, w: World) {
        let (_data, view) = w.open();
        advance_operation(
            &view,
            self.root.path(),
            &self.id,
            "build-1",
            &format!("{}T10:00:00Z", DATES[k]),
        )
        .unwrap();
    }

    /// The person fills every proposed BUY (at most 1000 shares, the volume of the world) except
    /// those of `skip`, and every proposed SELL in full.
    fn fill_all(&self, skip: &[&str]) {
        let store = self.store();
        for r in store.ledger(&self.id).unwrap() {
            if r.kind != LedgerKind::Proposed || skip.contains(&r.instrument_id.as_str()) {
                continue;
            }
            let q = if r.side == BoundSide::Buy {
                r.quantity.min(1000)
            } else {
                r.quantity
            };
            if q > 0 {
                let fill = LedgerFill {
                    quantity: q,
                    price: "1000".into(),
                    fee: None,
                };
                store
                    .record_fill(&self.id, &r.client_id, &fill, None, "2024-06-10T00:00:00Z")
                    .unwrap();
            }
        }
    }

    fn proposals_of(&self, day: &str) -> Vec<LedgerRow> {
        self.store()
            .ledger(&self.id)
            .unwrap()
            .into_iter()
            .filter(|r| r.decision_day == day && r.kind == LedgerKind::Proposed)
            .collect()
    }
}

/// A alone, the ramp of closes 1000, 1010, ...; from session 3 the closes are `f` times the
/// ramp's with the factor `f` on that session (a split `f` = 0.5 halves the price, a
/// consolidation `f` = 2.0 doubles it); a volume spike on session `spike`. With `back`, session
/// 4 has no price row (a row of no prices, as the production data has for a conversion on such
/// a day) and session 5 brings the factor `1 / f` back: a split followed by a consolidation.
fn world_adjusted(last: usize, f: f64, spike: usize, back: bool) -> World {
    let mut w = World::new("2024-06-03", "2024-07-12");
    for k in 0..=last {
        let ramp = 1000.0 + k as f64 * 10.0;
        let volume = if k == spike { 9000.0 } else { 1000.0 };
        match k {
            4 if back => w.factor_only(A, k, 1.0),
            5 if back => w.row(A, k, ramp, ramp, Some(volume), Some(1.0 / f)),
            _ => {
                let scaled = k >= 3 && !(back && k >= 5);
                let close = if scaled { ramp * f } else { ramp };
                let factor = if k == 3 { f } else { 1.0 };
                w.row(A, k, close, close, Some(volume), Some(factor));
            }
        }
    }
    w.classify(A);
    w
}

/// What a night of the operation across a conversion on session 3 comes to.
struct Night {
    /// The shares of the computation after the night's close.
    twin: u64,
    /// The shares of the ledger, as the fills add up and as they are converted.
    ledger_plain: Option<u64>,
    ledger_converted: Option<u64>,
    /// The computation's SELL for the next open and the proposals of the night.
    twin_sells: Option<u64>,
    proposals: Vec<LedgerRow>,
}

/// Nights 0..=`nights`, the person filling every proposal of the nights before the last.
fn across_a_conversion(f: f64, spike: usize, nights: usize, back: bool) -> Night {
    let b = Bench::new();
    for k in 0..=nights {
        b.night(k, world_adjusted(k, f, spike, back));
        if k < nights {
            b.fill_all(&[]);
        }
    }
    let store = b.store();
    let rows = store.ledger(&b.id).unwrap();
    let area = qrp_strategy::PreviewArea::open(&store.area(&b.id)).unwrap();
    let summary = area.summary().unwrap();
    let (_data, view) = world_adjusted(nights, f, spike, back).open();
    let until = qrp_data::Date::parse(DATES[nights]).unwrap();
    let held = |book: qrp_strategy::LedgerBook| book.held.get("JP_1301").copied();
    Night {
        twin: summary.open_holdings.first().map_or(0, |h| h.quantity),
        ledger_plain: held(qrp_strategy::ledger_book(&rows, 4_000_000.0)),
        ledger_converted: held(qrp_strategy::ledger_book_converted(
            &rows,
            4_000_000.0,
            &LedgerConversions::read(&view, &rows, until),
        )),
        twin_sells: summary
            .open_orders
            .first()
            .and_then(|o| o.estimated_quantity),
        proposals: b.proposals_of(DATES[nights]),
    }
}

fn the_sell(night: &Night) -> (u64, Option<BoundNote>) {
    assert_eq!(night.proposals.len(), 1, "{:?}", night.proposals);
    assert_eq!(night.proposals[0].side, BoundSide::Sell);
    (night.proposals[0].quantity, night.proposals[0].note)
}

#[test]
fn after_a_split_the_sell_is_of_all_the_shares_the_account_holds() {
    // 1,000 bought; the split of session 3 makes 2,000 (the computation's and the account's).
    let night = across_a_conversion(0.5, 5, 5, false);
    assert_eq!(night.twin, 2000);
    assert_eq!(
        (night.ledger_plain, night.ledger_converted),
        (Some(1000), Some(2000))
    );
    assert_eq!(night.twin_sells, Some(2000));
    assert_eq!(the_sell(&night), (2000, Some(BoundNote::AsComputed)));
}

#[test]
fn after_a_consolidation_the_sell_is_of_the_shares_the_account_holds_and_no_more() {
    let night = across_a_conversion(2.0, 5, 5, false);
    assert_eq!(night.twin, 500);
    assert_eq!(
        (night.ledger_plain, night.ledger_converted),
        (Some(1000), Some(500))
    );
    assert_eq!(night.twin_sells, Some(500));
    assert_eq!(the_sell(&night), (500, Some(BoundNote::AsComputed)));
}

#[test]
fn a_consolidation_that_leaves_a_fraction_cuts_the_shares_off_whole_as_the_computation_does() {
    // 1,000 shares, three for one: 333 whole shares (the broker pays the 1/3 in cash).
    let night = across_a_conversion(3.0, 5, 5, false);
    assert_eq!(night.twin, 333);
    assert_eq!(night.ledger_converted, Some(333));
    assert_eq!(the_sell(&night), (333, Some(BoundNote::AsComputed)));
}

#[test]
fn a_split_followed_by_a_consolidation_with_a_day_of_no_prices_between_gives_the_shares_back() {
    // The split of session 3, a day with no price row, the consolidation of session 5: 1,000
    // again; each factor is read on its own day, the day of no prices included.
    let night = across_a_conversion(0.5, 7, 7, true);
    assert_eq!(night.twin, 1000);
    assert_eq!(
        (night.ledger_plain, night.ledger_converted),
        (Some(1000), Some(1000))
    );
    assert_eq!(the_sell(&night), (1000, Some(BoundNote::AsComputed)));
}

#[test]
fn the_conversion_between_two_fills_converts_only_the_shares_bought_before_it() {
    // A BUY of 1,000 before the split (session 1's open) and one of 1,000 after (the fill of
    // session 4's open is after the conversion of session 3: not converted): 2,000 + 1,000.
    let b = Bench::new();
    let w = |last| world_adjusted(last, 0.5, 9, false);
    let (_data, view) = w(5).open();
    let rows = |fills: &[(&str, u64)]| -> Vec<LedgerRow> {
        fills
            .iter()
            .enumerate()
            .map(|(n, (day, quantity))| LedgerRow {
                n: n as u64 + 1,
                at: "2024-06-12T00:00:00Z".into(),
                kind: LedgerKind::Filled,
                reason: None,
                client_id: format!("q.{}.{day}.JP_1301.B", b.id),
                decision_day: (*day).to_owned(),
                instrument_id: "JP_1301".into(),
                side: BoundSide::Buy,
                quantity: *quantity,
                computed_quantity: None,
                reference_price: None,
                rank: None,
                note: None,
                price: Some("1000".into()),
                fee: None,
            })
            .collect()
    };
    // Decided on session 0 (fills on session 1) and on session 3 (fills on session 4).
    let ledger = rows(&[("2024-06-03", 1000), ("2024-06-06", 1000)]);
    let until = qrp_data::Date::parse("2024-06-10").unwrap();
    let conversions = LedgerConversions::read(&view, &ledger, until);
    let book = qrp_strategy::ledger_book_converted(&ledger, 0.0, &conversions);
    assert_eq!(book.held.get("JP_1301"), Some(&3000));
    // Decided on session 2 (fills on session 3, the day of the conversion): not converted.
    let ledger = rows(&[("2024-06-05", 1000)]);
    let conversions = LedgerConversions::read(&view, &ledger, until);
    let book = qrp_strategy::ledger_book_converted(&ledger, 0.0, &conversions);
    assert_eq!(book.held.get("JP_1301"), Some(&1000));
}

#[test]
fn the_night_before_a_conversion_is_in_the_units_before_it_and_the_next_night_puts_it_right() {
    // The SELL is decided on session 2 (the spike), for the open of session 3: the day of the
    // split, whose factor is not known on the night. The proposal is in the units of the night
    // (1,000); the broker sells 1,000 of the 2,000 it holds then, and the computation sells all
    // 2,000. The ledger (1,000 filled, converted to 2,000, 1,000 sold) holds 1,000 the
    // computation does not: the next night sells it, as a holding the computation neither
    // holds nor sells.
    let b = Bench::new();
    for k in 0..=2 {
        b.night(k, world_adjusted(k, 0.5, 2, false));
        b.fill_all(&[]);
    }
    let night_2 = b.proposals_of(DATES[2]);
    assert_eq!(
        night_2.last().map(|r| (r.side, r.quantity)),
        Some((BoundSide::Sell, 1000))
    );
    b.night(3, world_adjusted(3, 0.5, 2, false));
    let night_3: Vec<LedgerRow> = b
        .proposals_of(DATES[3])
        .into_iter()
        .filter(|r| r.side == BoundSide::Sell)
        .collect();
    assert_eq!(night_3.len(), 1, "{night_3:?}");
    assert_eq!(
        (night_3[0].side, night_3[0].quantity, night_3[0].note),
        (BoundSide::Sell, 1000, Some(BoundNote::SellNotInComputation))
    );
}

#[test]
fn a_ledger_that_holds_more_than_the_computation_keeps_its_excess_in_the_units_of_the_account() {
    // The person bought the 3,000 proposed where the computation filled 1,000 (its volume
    // bound): after the split 6,000 against 2,000, both doubled: the SELL is of the 6,000.
    let b = Bench::new();
    b.night(0, world_adjusted(0, 0.5, 5, false));
    let store = b.store();
    for r in b.proposals_of(DATES[0]) {
        let fill = LedgerFill {
            quantity: r.quantity,
            price: "1000".into(),
            fee: None,
        };
        store
            .record_fill(&b.id, &r.client_id, &fill, None, "2024-06-04T00:00:00Z")
            .unwrap();
    }
    for k in 1..=5 {
        b.night(k, world_adjusted(k, 0.5, 5, false));
    }
    let rows = store.ledger(&b.id).unwrap();
    let (_data, view) = world_adjusted(5, 0.5, 5, false).open();
    let until = qrp_data::Date::parse(DATES[5]).unwrap();
    let book = qrp_strategy::ledger_book_converted(
        &rows,
        4_000_000.0,
        &LedgerConversions::read(&view, &rows, until),
    );
    assert_eq!(book.held.get("JP_1301"), Some(&6000));
    let area = qrp_strategy::PreviewArea::open(&store.area(&b.id)).unwrap();
    assert_eq!(area.summary().unwrap().open_holdings[0].quantity, 2000);
    let sell = b.proposals_of(DATES[5]);
    assert_eq!(sell.len(), 1);
    assert_eq!((sell[0].side, sell[0].quantity), (BoundSide::Sell, 6000));
}
