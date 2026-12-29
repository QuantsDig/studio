//! The brokers' rules that the runs follow (trading.md §4.4), by provider. Backtest, Paper
//! and Live are the same engine; a broker's rule that changes the result (what a BUY
//! placed before the open holds of the buying power) is the provider's, so that a
//! Preview sizes its BUYs as the provider's Live orders would be.

use qrp_engine::{BuyHold, Costs, Decimal, Fees, Sizing};
use serde::{Deserialize, Serialize};

/// 立花証券 e支店: a market BUY holds the upper price limit × shares + the commission of
/// the buying power (https://www.e-shiten.jp/TorihikiRule/rule/order-op.html), so the
/// lots are decided at D from D's cash. **Unconfirmed**: whether a SELL placed before the
/// open adds its expected proceeds; until confirmed they are not counted.
pub const TACHIBANA: Sizing = Sizing::AtDecision(BuyHold::UpperLimit);

/// 立花証券 e支店・個別手数料コース: the commission of one order by its gross, tax-included
/// yen (https://www.e-shiten.jp/TorihikiRule/cost/, checked 2026-10-28; costs.md §3).
pub const TACHIBANA_FEES: Fees = Fees::Tiered {
    tiers: &[
        (100_000, 77),
        (200_000, 99),
        (500_000, 187),
        (1_000_000, 341),
        (1_500_000, 407),
        (3_000_000, 473),
        (6_000_000, 814),
        (10_000_000, 869),
    ],
    beyond: 1_100,
};

/// Interactive Brokers 証券・固定: 0.08% of the gross, at least 80 yen, plus 10% tax
/// (0.088%, at least 88). How the yen below one are rounded is unconfirmed: not rounded.
pub const IB_FIXED_FEES: Fees = Fees::RateMin {
    rate: Decimal::from_parts(88, 0, 0, false, 5),
    min: Decimal::from_parts(88, 0, 0, false, 0),
};

/// kabuステーション（三菱UFJ eスマート証券）・SORを選ばない現物: the commission of one order
/// by its gross, tax-included yen with the yen below one cut off (https://kabu.com/item/stock/cost.html,
/// checked 2026-11-15; costs.md §3). Above 1,000,000 yen: 0.099% + 99 yen, at most 4,059.
pub const KABU_NO_SOR_FEES: Fees = Fees::TieredRate {
    tiers: &[
        (50_000, 55),
        (100_000, 99),
        (200_000, 115),
        (500_000, 275),
        (1_000_000, 535),
    ],
    rate: Decimal::from_parts(99, 0, 0, false, 5),
    add: 99,
    cap: 4_059,
};

/// The providers a run can follow (costs.md §3). Each holds the BUYs' buying power as
/// [`TACHIBANA`] does; they differ in the commission.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Provider {
    /// A rate (`Costs::commission_rate`), to compare runs.
    #[default]
    #[serde(rename = "RATE")]
    Rate,
    #[serde(rename = "TACHIBANA")]
    Tachibana,
    #[serde(rename = "IB_FIXED")]
    IbFixed,
    /// 0 yen.
    #[serde(rename = "MOOMOO")]
    Moomoo,
    /// kabuステーション with the SOR order: 0 yen (the commission is free from 2026-05-18
    /// for the SOR; **unconfirmed**: whether an order by the API is the free SOR order).
    #[serde(rename = "KABU_SOR")]
    KabuSor,
    /// kabuステーション without the SOR: the table of [`KABU_NO_SOR_FEES`].
    #[serde(rename = "KABU_NO_SOR")]
    KabuNoSor,
}

impl Provider {
    pub const ALL: [Provider; 6] = [
        Provider::Rate,
        Provider::Tachibana,
        Provider::IbFixed,
        Provider::Moomoo,
        Provider::KabuSor,
        Provider::KabuNoSor,
    ];

    /// The id of costs.md §3.
    pub fn id(self) -> &'static str {
        match self {
            Provider::Rate => "RATE",
            Provider::Tachibana => "TACHIBANA",
            Provider::IbFixed => "IB_FIXED",
            Provider::Moomoo => "MOOMOO",
            Provider::KabuSor => "KABU_SOR",
            Provider::KabuNoSor => "KABU_NO_SOR",
        }
    }

    pub fn from_id(id: &str) -> Option<Provider> {
        Provider::ALL.into_iter().find(|p| p.id() == id)
    }

    /// The commission: `Fees::Rate` takes `Costs::commission_rate`, which every other
    /// provider needs to be 0 ([`Provider::costs`]).
    pub fn fees(self) -> Fees {
        match self {
            Provider::Rate | Provider::Moomoo | Provider::KabuSor => Fees::Rate,
            Provider::Tachibana => TACHIBANA_FEES,
            Provider::IbFixed => IB_FIXED_FEES,
            Provider::KabuNoSor => KABU_NO_SOR_FEES,
        }
    }

    /// `costs` for a run of this provider: the commission rate is the given one for
    /// `Rate` and 0 for the others (their commission is the broker's table).
    pub fn costs(self, mut costs: Costs) -> Costs {
        if self != Provider::Rate {
            costs.commission_rate = 0.0;
        }
        costs
    }
}

/// What a broker declares of its accounts (quantity-engine.md §4.1c): the terms a run takes
/// when its request does not give them. A term the broker's pages were not read for is not
/// here, and nothing stands in for it.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountRules {
    /// Whether the expected cash of the SELLs not yet filled counts for the BUYs placed
    /// before the same open (`same_morning`) or not (`next_decision`); absent when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proceeds: Option<crate::ProceedsRule>,
    /// The terms of margin purchases; absent for an account without them (or unread).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin: Option<MarginRules>,
    /// The day the terms were read (`YYYY-MM-DD`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
}

/// The terms of a broker's margin purchases. Each is absent when unknown.
#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarginRules {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_rate: Option<f64>,
    /// The rate of leveraged and inverse ETFs and ETNs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_rate_leveraged: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_margin_jpy: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interest_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term_months: Option<u32>,
}

impl Provider {
    /// What the broker of this table declares of its accounts, as far as its public pages
    /// were read (costs.md §3): kabuステーション's standardized margin purchases, read on
    /// 2026-12-13. `None` for the brokers not read yet, and for `RATE` (no broker).
    pub fn account_rules(self) -> Option<AccountRules> {
        match self {
            Provider::KabuSor | Provider::KabuNoSor => Some(AccountRules {
                proceeds: None,
                margin: Some(MarginRules {
                    margin_rate: Some(0.30),
                    margin_rate_leveraged: Some(0.60),
                    min_margin_jpy: Some(300_000),
                    maintenance_rate: Some(0.20),
                    interest_rate: Some(0.028),
                    term_months: Some(6),
                }),
                as_of: Some("2026-12-13".to_owned()),
            }),
            Provider::Rate | Provider::Tachibana | Provider::IbFixed | Provider::Moomoo => None,
        }
    }
}
