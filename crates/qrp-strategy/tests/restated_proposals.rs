//! A bound operation whose re-run no longer reproduces its record (`restated`): the orders
//! proposed for the next open are the re-run's, corrected by what the ledger of fills really
//! holds, never by the record.

mod common;

use common::*;
use qrp_strategy::{
    AccountKind, AddBuyRule, BoundNote, BoundSide, LedgerFill, LedgerKind, LedgerRow,
    OperationAccount, OperationDefinition, OperationStore, SettingsRecord, advance_operation,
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

/// Sessions `0..=last` of A and B; a volume of 9000 on the session of each spike.
fn world(last: usize, spike_a: Option<usize>, spike_b: Option<usize>) -> World {
    world_high(last, spike_a, spike_b, None)
}

/// `world` with A at a volume of 9000 on every session from `high_from` on.
fn world_high(
    last: usize,
    spike_a: Option<usize>,
    spike_b: Option<usize>,
    high_from: Option<usize>,
) -> World {
    let mut w = World::new("2024-06-03", "2024-07-12");
    for k in 0..=last {
        for (code, spike, base) in [(A, spike_a, 1000.0), (B, spike_b, 2000.0)] {
            let close = base + k as f64 * 100.0;
            let high = code == A && high_from.is_some_and(|f| k >= f);
            let volume = if spike == Some(k) || high {
                9000.0
            } else {
                1000.0
            };
            w.row(code, k, base, close, Some(volume), Some(1.0));
        }
    }
    w.classify(A);
    w.classify(B);
    w
}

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

    /// The first four sessions as they were received: both stocks held by the twin, A held
    /// really too; B was never filled (the person missed it).
    fn first_four_sessions(&self) {
        for k in 0..=3 {
            self.night(k, world(k, None, None));
            self.fill_all(&["JP_1302"]);
        }
    }
}

#[test]
fn after_a_restatement_the_twin_of_the_rerun_gives_the_orders_and_the_ledger_what_is_held() {
    let b = Bench::new();
    b.first_four_sessions();
    let recorded = b.store().journal(&b.id).unwrap();
    assert!(b.store().restated_now(&b.id).is_none());
    // The data are received again: A is at a volume of 9000 on every session. The re-run never
    // holds A (the record says it did, and the ledger says a share of 1000 really is held).
    for k in 4..=6 {
        b.night(k, world_high(k, None, None, Some(0)));
    }
    let store = b.store();
    let restated = store
        .restated_now(&b.id)
        .expect("the re-run differs from the record");
    assert_eq!(restated.day, "2024-06-04");
    assert!(restated.holdings_differ);
    // The record is not rewritten: the lines before the re-run are what they were.
    let journal = store.journal(&b.id).unwrap();
    assert_eq!(&journal[..recorded.len()], &recorded[..]);
    // Every night what the ledger holds and the re-run neither holds nor sells is sold, in full
    // and never more; nothing of A is bought; B (never filled) is not bought again.
    for date in &DATES[4..=6] {
        let orders = b.proposals_of(date);
        let a: Vec<_> = orders
            .iter()
            .filter(|r| r.instrument_id == "JP_1301")
            .collect();
        assert_eq!(a.len(), 1, "{date}: {orders:?}");
        assert_eq!((a[0].side, a[0].quantity), (BoundSide::Sell, 1000));
        assert_eq!(a[0].note, Some(BoundNote::SellNotInComputation));
        assert!(
            orders.iter().all(|r| r.side == BoundSide::Sell),
            "{orders:?}"
        );
    }
    let held = qrp_strategy::ledger_book(&store.ledger(&b.id).unwrap(), 4_000_000.0).held;
    assert_eq!(held.get("JP_1301"), Some(&1000));
    assert_eq!(held.get("JP_1302"), None);
}

#[test]
fn a_twin_that_sold_and_bought_again_gives_a_sell_of_what_is_held_and_its_own_buy() {
    let b = Bench::new();
    b.first_four_sessions();
    // The data are received again with a spike of A on session 3 (the day the record held it
    // on): the twin sells A at session 4's open and buys it again; no SELL was ever proposed.
    b.night(4, world(4, Some(3), None));
    let orders = b.proposals_of(DATES[4]);
    let of = |side| {
        orders
            .iter()
            .find(|r| r.instrument_id == "JP_1301" && r.side == side)
    };
    let sell = of(BoundSide::Sell).expect("the held A is sold");
    assert_eq!(
        (sell.quantity, sell.note),
        (1000, Some(BoundNote::SellNotInComputation))
    );
    let buy = of(BoundSide::Buy).expect("the twin's own BUY of A");
    assert_eq!(
        (buy.quantity, buy.note),
        (1100, Some(BoundNote::AsComputed))
    );
}

#[test]
fn a_sell_that_did_not_fill_leaves_more_in_the_ledger_than_the_twin_holds_and_nothing_sells_it() {
    let b = Bench::new();
    b.first_four_sessions();
    // The night after the twin sold A and bought it again: SELL 1000 and BUY 1100 are proposed.
    b.night(4, world(4, Some(3), None));
    // The SELL does not fill (nothing in the twin's rules says so: a rejection, a thin book); the
    // BUY does, at the twin's own 1000 shares.
    let store = b.store();
    for r in b.proposals_of(DATES[4]) {
        if r.side == BoundSide::Buy {
            let fill = LedgerFill {
                quantity: 1000,
                price: "1500".into(),
                fee: None,
            };
            store
                .record_fill(&b.id, &r.client_id, &fill, None, "2024-06-10T00:00:00Z")
                .unwrap();
        }
    }
    let held = |store: &OperationStore, id: &str| {
        qrp_strategy::ledger_book(&store.ledger(id).unwrap(), 4_000_000.0)
            .held
            .get("JP_1301")
            .copied()
    };
    assert_eq!(
        held(&store, &b.id),
        Some(2000),
        "the old 1000 and the new 1000"
    );
    // The next night the twin holds the 1000 it bought and sells nothing: the ledger's other
    // 1000 is neither sold nor shown as a shortfall, and stays until the twin's next SELL.
    b.night(5, world(5, Some(3), None));
    let orders = b.proposals_of(DATES[5]);
    assert!(
        orders.iter().all(|r| r.instrument_id != "JP_1301"),
        "{orders:?}"
    );
    assert_eq!(held(&store, &b.id), Some(2000));
}

/// A alone: the ramp of closes with a factor `f` on session `at` (the closes from there are
/// `f` times the ramp's: a split `f` = 0.5 halves the price, a consolidation `f` = 2.0 doubles
/// it) and a volume spike on session `spike`.
fn world_adjusted(last: usize, at: usize, f: f64, spike: usize) -> World {
    let mut w = World::new("2024-06-03", "2024-07-12");
    for k in 0..=last {
        let ramp = 1000.0 + k as f64 * 10.0;
        let (close, factor) = if k >= at {
            (ramp * f, if k == at { f } else { 1.0 })
        } else {
            (ramp, 1.0)
        };
        let volume = if k == spike { 9000.0 } else { 1000.0 };
        w.row(A, k, close, close, Some(volume), Some(factor));
    }
    w.classify(A);
    w
}

/// The nights 0..=5 of a bound operation across a split or a consolidation on session 3, the
/// person filling every proposal: the twin's holdings, the ledger's (as the fills add up and as
/// they are converted), and the night-5 SELL.
fn across_a_conversion(f: f64) -> (u64, (Option<u64>, Option<u64>), u64, u64) {
    let b = Bench::new();
    for k in 0..=5 {
        b.night(k, world_adjusted(k, 3, f, 5));
        if k < 5 {
            b.fill_all(&[]);
        }
    }
    let store = b.store();
    let rows = store.ledger(&b.id).unwrap();
    let held = |book: qrp_strategy::LedgerBook| book.held.get("JP_1301").copied();
    let (_data, view) = world_adjusted(5, 3, f, 5).open();
    let until = qrp_data::Date::parse(DATES[5]).unwrap();
    let ledger = (
        held(qrp_strategy::ledger_book(&rows, 4_000_000.0)),
        held(qrp_strategy::ledger_book_converted(
            &rows,
            4_000_000.0,
            &qrp_strategy::LedgerConversions::read(&view, &rows, until),
        )),
    );
    let area = qrp_strategy::PreviewArea::open(&store.area(&b.id)).unwrap();
    let twin = area.summary().unwrap().open_holdings[0].quantity;
    let sells = b.proposals_of(DATES[5]);
    assert_eq!(sells.len(), 1, "{sells:?}");
    assert_eq!(sells[0].side, BoundSide::Sell);
    let twin_sells = area.summary().unwrap().open_orders[0]
        .estimated_quantity
        .unwrap();
    (twin, ledger, twin_sells, sells[0].quantity)
}

// The ledger converts the shares a split or a consolidation changes, as the computation does
// (the fills before the conversion are read in the units after it): the SELL the person is
// asked for is of the shares the account holds. The sums of the fills alone are not (the
// `plain` figure): that is what these tests used to pin, before the ledger was converted.
#[test]
fn across_a_split_the_sell_is_of_the_shares_the_account_holds() {
    let (twin, (plain, converted), twin_sells, proposed) = across_a_conversion(0.5);
    assert_eq!(
        (twin, plain, converted, twin_sells),
        (2000, Some(1000), Some(2000), 2000)
    );
    // The account holds 2,000 after the split, as the computation does: all 2,000 are proposed.
    assert_eq!(proposed, 2000);
}

#[test]
fn across_a_consolidation_the_sell_is_of_the_shares_the_account_holds() {
    let (twin, (plain, converted), twin_sells, proposed) = across_a_conversion(2.0);
    assert_eq!(
        (twin, plain, converted, twin_sells),
        (500, Some(1000), Some(500), 500)
    );
    // The account holds 500 after the consolidation: 500 are proposed, not the 1,000 the fills
    // add up to.
    assert_eq!(proposed, 500);
}

#[test]
fn on_the_morning_of_a_conversion_the_sell_is_still_in_the_units_before_it() {
    // What stays open (known-limits R36): a SELL decided on the night before the conversion's
    // session is filled at that session's open, when the account holds the converted shares,
    // and the night does not know the factor. A split 0.5 with the spike on session 2: the
    // computation sells all it holds (the SELL of session 3's open) and the ledger proposes
    // its 1,000 in the units of the night; the account holds 2,000 then.
    let b = Bench::new();
    for k in 0..=2 {
        b.night(k, world_adjusted(k, 3, 0.5, 2));
        if k < 2 {
            b.fill_all(&[]);
        }
    }
    let sells = b.proposals_of(DATES[2]);
    assert_eq!(sells.len(), 1, "{sells:?}");
    assert_eq!((sells[0].side, sells[0].quantity), (BoundSide::Sell, 1000));
    // The factor is on session 3: the next night's data has it, and the same ledger is read
    // as 2,000 until the SELL fills (the proposal of night 3 puts the rest right: see
    // `ledger_conversion.rs`, the night before a conversion).
    let area = qrp_strategy::PreviewArea::open(&b.store().area(&b.id)).unwrap();
    assert_eq!(
        area.summary().unwrap().open_orders[0].estimated_quantity,
        Some(1000)
    );
}
