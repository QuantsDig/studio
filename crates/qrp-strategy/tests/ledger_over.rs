//! What the ledger of fills holds more of than the computation the proposals are made from
//! (`ledger_over`): on a night that re-runs the past without a new day, and across a
//! conversion of the shares (a split or a consolidation).

mod common;

use common::*;
use qrp_strategy::{
    AccountKind, AddBuyRule, BoundSide, LedgerConversions, LedgerFill, LedgerKind, LedgerOver,
    OperationAccount, OperationDefinition, OperationStore, SettingsRecord, advance_operation,
    ledger_over,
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

    /// The first four sessions as they were received: both stocks held by the twin, A held
    /// really too; B was never filled (the person missed it).
    fn first_four_sessions(&self) {
        for k in 0..=3 {
            self.night(k, world(k, None, None));
            self.fill_all(&["JP_1302"]);
        }
    }
}

/// What the ledger holds more of than the computation, the ledger's shares converted by the
/// factors of `w` (the data of the last night) up to the computation's decision day.
fn over_in(b: &Bench, w: World) -> Vec<LedgerOver> {
    let store = b.store();
    let (day, holdings) = store
        .computed_holdings(&b.id)
        .expect("the operation has run");
    let rows = store.ledger(&b.id).unwrap();
    let (_data, view) = w.open();
    ledger_over(
        &rows,
        &holdings,
        &LedgerConversions::read(&view, &rows, day),
    )
}

/// [`over_in`] with no conversion (the fills as they add up).
fn over_unconverted(b: &Bench) -> Vec<LedgerOver> {
    let store = b.store();
    let (_, holdings) = store.computed_holdings(&b.id).unwrap();
    ledger_over(
        &store.ledger(&b.id).unwrap(),
        &holdings,
        &LedgerConversions::none(),
    )
}

fn held(b: &Bench, instrument: &str) -> (Option<u64>, Option<u64>) {
    let store = b.store();
    let book = qrp_strategy::ledger_book(&store.ledger(&b.id).unwrap(), 4_000_000.0);
    let computed = store
        .computed_holdings(&b.id)
        .unwrap()
        .1
        .iter()
        .find(|h| h.instrument_id == instrument)
        .map(|h| h.quantity);
    (book.held.get(instrument).copied(), computed)
}

/// A alone, the ramp of closes 1000, 1010, ... at a volume of 1000 (held from session 1, never
/// sold); from session 3 the closes are `f` times the ramp's with the factor `f` on that session.
/// With `back`, session 4 has no price row and session 5 brings the factor `1 / f` back.
fn world_adjusted(last: usize, f: f64, back: bool) -> World {
    let mut w = World::new("2024-06-03", "2024-07-12");
    for k in 0..=last {
        let ramp = 1000.0 + k as f64 * 10.0;
        match k {
            4 if back => w.factor_only(A, k, 1.0),
            5 if back => w.row(A, k, ramp, ramp, Some(1000.0), Some(1.0 / f)),
            _ => {
                let scaled = k >= 3 && !(back && k >= 5);
                let close = if scaled { ramp * f } else { ramp };
                let factor = if k == 3 { f } else { 1.0 };
                w.row(A, k, close, close, Some(1000.0), Some(factor));
            }
        }
    }
    w.classify(A);
    w
}

/// [`world_adjusted`]'s split of session 3 with A at a volume of 9000 throughout.
fn world_held_never(last: usize) -> World {
    let mut w = World::new("2024-06-03", "2024-07-12");
    for k in 0..=last {
        let ramp = 1000.0 + k as f64 * 10.0;
        let close = if k >= 3 { ramp * 0.5 } else { ramp };
        let factor = if k == 3 { 0.5 } else { 1.0 };
        w.row(A, k, close, close, Some(9000.0), Some(factor));
    }
    w.classify(A);
    w
}

/// Nights 0..=`nights` across the conversion, every proposal filled: the operation afterwards.
fn across(f: f64, nights: usize, back: bool) -> Bench {
    let b = Bench::new();
    for k in 0..=nights {
        b.night(k, world_adjusted(k, f, back));
        b.fill_all(&[]);
    }
    b
}

#[test]
fn after_a_split_a_consolidation_or_both_the_ledger_is_not_told_as_holding_more() {
    for (f, nights, back, twin) in [
        (0.5, 5, false, 2000),
        (2.0, 5, false, 500),
        (0.5, 7, true, 1000),
    ] {
        let b = across(f, nights, back);
        let (plain, computed) = held(&b, "JP_1301");
        assert_eq!(
            (plain, computed),
            (Some(1000), Some(twin)),
            "f {f}, back {back}"
        );
        assert_eq!(
            over_in(&b, world_adjusted(nights, f, back)),
            [],
            "f {f}, back {back}"
        );
    }
    // Unconverted, the consolidation's 1,000 shares of the fills would read as 500 over.
    let b = across(2.0, 5, false);
    assert_eq!(
        over_unconverted(&b),
        [LedgerOver {
            instrument_id: "JP_1301".into(),
            held_quantity: 1000,
            computed_quantity: 500,
        }]
    );
}

#[test]
fn a_holding_more_than_the_computation_is_told_in_shares_after_the_conversion() {
    // 1,000 held across the split (2,000 converted); the re-run on the same last day no longer
    // holds A: the ledger's 2,000 are told, not the 1,000 the fills add up to.
    let b = across(0.5, 5, false);
    // The data are received again with A at a volume above the exit's throughout: the re-run
    // never holds it.
    b.night(5, world_held_never(5));
    assert_eq!(
        over_in(&b, world_held_never(5)),
        [LedgerOver {
            instrument_id: "JP_1301".into(),
            held_quantity: 2000,
            computed_quantity: 0,
        }]
    );
}

#[test]
fn a_night_that_reruns_the_past_without_a_new_day_compares_with_the_rerun_not_the_record() {
    let b = Bench::new();
    b.first_four_sessions();
    // Both hold A: nothing is over.
    assert_eq!(held(&b, "JP_1301"), (Some(1000), Some(1000)));
    assert!(over_unconverted(&b).is_empty());
    let journal = b.store().journal(&b.id).unwrap();
    // The data are received again on the same last day: A is at a volume of 9000 throughout,
    // and the re-run never holds it. No day is added to the record.
    b.night(3, world_high(3, None, None, Some(0)));
    let store = b.store();
    assert!(store.restated_now(&b.id).is_some());
    let after = store.journal(&b.id).unwrap();
    assert_eq!(after, journal, "the record is not rewritten nor added to");
    // The record's last day still holds A; the computation the proposals are made from does not.
    let last = after.last().unwrap();
    assert!(
        last.holdings
            .iter()
            .any(|h| h.instrument_id == "JP_1301" && h.quantity == 1000)
    );
    assert_eq!(
        over_unconverted(&b),
        [LedgerOver {
            instrument_id: "JP_1301".into(),
            held_quantity: 1000,
            computed_quantity: 0,
        }]
    );
}

#[test]
fn an_operation_with_no_computation_yet_has_nothing_to_compare() {
    let b = Bench::new();
    assert_eq!(b.store().computed_holdings(&b.id), None);
}
