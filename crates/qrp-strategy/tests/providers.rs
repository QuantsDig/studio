//! The commission tables of costs.md §3 at their edges: each fill is charged the broker's
//! table for its own gross (the number of yen of `quantity × price`), checked against a
//! table written out here from the page, not from `providers.rs`.

use std::collections::HashMap;
use std::str::FromStr;

use qrp_data::Date;
use qrp_engine::{
    Bar, BuyHold, Candidate, Costs, Decimal, Engine, FactorRow, Instrument, Quotes, Sizing,
    upper_limit,
};
use qrp_strategy::providers::Provider;

const A: Instrument = 0;

fn day(n: i32) -> Date {
    Date(Date::parse("2024-06-03").unwrap().0 + n)
}

#[derive(Default)]
struct Session(HashMap<Instrument, Bar>);

impl Session {
    fn at(price: f64) -> Session {
        let mut bars = HashMap::new();
        bars.insert(
            A,
            Bar {
                open: price,
                high: price,
                low: price,
                close: price,
            },
        );
        Session(bars)
    }
}

impl Quotes for Session {
    fn bar(&self, i: Instrument) -> Option<Bar> {
        self.0.get(&i).copied()
    }

    fn factor(&self, _: Instrument) -> FactorRow {
        FactorRow::Value(1.0)
    }
}

/// The 立花証券 e支店・個別手数料コース of costs.md §3 (tax included): the commission while
/// the gross is at most the first number.
const TACHIBANA: [(i64, i64); 8] = [
    (100_000, 77),
    (200_000, 99),
    (500_000, 187),
    (1_000_000, 341),
    (1_500_000, 407),
    (3_000_000, 473),
    (6_000_000, 814),
    (10_000_000, 869),
];
const TACHIBANA_BEYOND: i64 = 1_100;

fn tachibana(gross: i64) -> Decimal {
    let yen = TACHIBANA
        .iter()
        .find(|(edge, _)| gross <= *edge)
        .map_or(TACHIBANA_BEYOND, |(_, fee)| *fee);
    Decimal::from(yen)
}

/// Interactive Brokers 証券・固定: 0.08% plus the 10% tax (0.088%), at least 88 yen, the yen
/// below one not rounded.
fn ib_fixed(gross: i64) -> Decimal {
    let fee = Decimal::from(gross) * Decimal::from_str("0.00088").unwrap();
    fee.max(Decimal::from(88))
}

fn moomoo(_: i64) -> Decimal {
    Decimal::ZERO
}

/// Buy one lot and sell it at the same price: the fee of each fill. `gross` is the yen of
/// the 100 shares; the price is `gross / 100` (two decimals at most), the bar one price
/// all day.
fn fees_of_a_round_trip(provider: Provider, gross: i64) -> (Decimal, Decimal) {
    let price = gross as f64 / 100.0;
    let costs = provider.costs(Costs {
        commission_rate: 0.0,
        slippage_bps: 0.0,
        withholding_tax: false,
    });
    // One lot at the upper limit of the close holds `upper × 100` and the commission:
    // 1.5 times the first is above one lot and under two for every table.
    let upper = upper_limit(Decimal::from_str(&price.to_string()).unwrap()).unwrap();
    let cash = (upper * Decimal::from(150)).floor();
    let mut engine = Engine::new(cash, costs, 100)
        .unwrap()
        .with_sizing(Sizing::AtDecision(BuyHold::UpperLimit))
        .with_fees(provider.fees())
        .unwrap();
    let candidate = |exit: bool| Candidate {
        instrument: A,
        exit: Some(exit),
        buy_rank: if exit { None } else { Some(1) },
        exit1: false,
        delisting: false,
    };
    let mut buys = [candidate(false)];
    engine.limit_buys(day(0), &mut buys, |_| price).unwrap();
    engine.decide(day(0), &buys, |_| true).unwrap();
    // The fee is what the cash lost beyond the gross (exact, in decimal).
    let gross = Decimal::from(gross);
    let before = engine.cash();
    let bought = engine.open(day(1), &Session::at(price)).unwrap();
    let buy = bought.orders[0].fill.expect("the buy fills");
    assert_eq!(buy.quantity, 100, "one lot at {gross}");
    let buy_fee = before - gross - engine.cash();
    engine.close(&Session::at(price)).unwrap();
    engine.decide(day(1), &[candidate(true)], |_| true).unwrap();
    let before = engine.cash();
    let sold = engine.open(day(2), &Session::at(price)).unwrap();
    let sell = sold.orders[0].fill.expect("the sell fills");
    assert_eq!(sell.quantity, -100);
    let sell_fee = gross - (engine.cash() - before);
    (buy_fee, sell_fee)
}

fn edges() -> Vec<i64> {
    let mut grosses = vec![10_000, 50_000, 99_999];
    for (edge, _) in TACHIBANA {
        grosses.extend([edge - 1, edge, edge + 1]);
    }
    grosses
}

#[test]
fn the_tachibana_table_charges_the_tier_of_each_fills_gross_at_every_edge() {
    for gross in edges() {
        let (buy, sell) = fees_of_a_round_trip(Provider::Tachibana, gross);
        assert_eq!(buy, tachibana(gross), "buy at {gross}");
        assert_eq!(sell, tachibana(gross), "sell at {gross}");
    }
}

#[test]
fn the_edge_itself_is_the_cheaper_tier() {
    // "100,000 yen or less" is 77 and 100,001 is 99; the same at the last edge.
    assert_eq!(
        fees_of_a_round_trip(Provider::Tachibana, 100_000).0,
        Decimal::from(77)
    );
    assert_eq!(
        fees_of_a_round_trip(Provider::Tachibana, 100_001).0,
        Decimal::from(99)
    );
    assert_eq!(
        fees_of_a_round_trip(Provider::Tachibana, 10_000_000).0,
        Decimal::from(869)
    );
    assert_eq!(
        fees_of_a_round_trip(Provider::Tachibana, 10_000_001).0,
        Decimal::from(1_100)
    );
}

#[test]
fn ib_fixed_is_the_minimum_below_the_crossover_and_the_rate_above_it() {
    // 88 yen / 0.088% = 100,000 yen: at it the rate and the minimum are the same.
    for gross in [
        10_000, 50_000, 99_999, 100_000, 100_001, 100_100, 1_000_000, 10_000_001,
    ] {
        let (buy, sell) = fees_of_a_round_trip(Provider::IbFixed, gross);
        assert_eq!(buy, ib_fixed(gross), "buy at {gross}");
        assert_eq!(sell, ib_fixed(gross), "sell at {gross}");
    }
    assert_eq!(
        fees_of_a_round_trip(Provider::IbFixed, 99_999).0,
        Decimal::from(88)
    );
    assert_eq!(
        fees_of_a_round_trip(Provider::IbFixed, 100_100).0,
        Decimal::from_str("88.088").unwrap()
    );
}

#[test]
fn moomoo_charges_nothing() {
    for gross in [10_000, 100_000, 10_000_001] {
        let (buy, sell) = fees_of_a_round_trip(Provider::Moomoo, gross);
        assert_eq!((buy, sell), (moomoo(gross), moomoo(gross)), "{gross}");
    }
}

/// kabuステーション・SORなしの現物 (costs.md §3, tax included): the commission while the gross
/// is at most the first number; above the last, 0.099% + 99 yen with the yen below one cut off,
/// at most 4,059.
const KABU_NO_SOR: [(i64, i64); 5] = [
    (50_000, 55),
    (100_000, 99),
    (200_000, 115),
    (500_000, 275),
    (1_000_000, 535),
];

fn kabu_no_sor(gross: i64) -> Decimal {
    if let Some((_, fee)) = KABU_NO_SOR.iter().find(|(edge, _)| gross <= *edge) {
        return Decimal::from(*fee);
    }
    // Integer arithmetic: gross × 99 / 100,000 cut off, plus 99.
    Decimal::from((gross * 99 / 100_000 + 99).min(4_059))
}

#[test]
fn kabu_without_the_sor_follows_the_table_at_every_edge() {
    let mut grosses = vec![10_000, 50_000, 99_999, 1_500_000, 3_999_999, 10_000_001];
    for (edge, _) in KABU_NO_SOR {
        grosses.extend([edge - 1, edge, edge + 1]);
    }
    for gross in grosses {
        let (buy, sell) = fees_of_a_round_trip(Provider::KabuNoSor, gross);
        assert_eq!(buy, kabu_no_sor(gross), "buy at {gross}");
        assert_eq!(sell, kabu_no_sor(gross), "sell at {gross}");
    }
}

#[test]
fn kabu_without_the_sor_cuts_the_yen_below_one_and_caps_at_4059() {
    // 1,000,001 × 0.099% = 990.00099 → 990, plus 99.
    assert_eq!(
        fees_of_a_round_trip(Provider::KabuNoSor, 1_000_001).0,
        Decimal::from(1_089)
    );
    // 1,500,000 × 0.099% = 1,485, plus 99.
    assert_eq!(
        fees_of_a_round_trip(Provider::KabuNoSor, 1_500_000).0,
        Decimal::from(1_584)
    );
    // The cap is reached at 4,000,000 (3,960 + 99 = 4,059) and holds above it.
    assert_eq!(
        fees_of_a_round_trip(Provider::KabuNoSor, 4_000_000).0,
        Decimal::from(4_059)
    );
    assert_eq!(
        fees_of_a_round_trip(Provider::KabuNoSor, 10_000_001).0,
        Decimal::from(4_059)
    );
}

#[test]
fn kabu_with_the_sor_charges_nothing() {
    for gross in [10_000, 100_000, 10_000_001] {
        let (buy, sell) = fees_of_a_round_trip(Provider::KabuSor, gross);
        assert_eq!((buy, sell), (Decimal::ZERO, Decimal::ZERO), "{gross}");
    }
}

#[test]
fn every_provider_id_is_read_back() {
    for provider in Provider::ALL {
        assert_eq!(Provider::from_id(provider.id()), Some(provider));
    }
}
