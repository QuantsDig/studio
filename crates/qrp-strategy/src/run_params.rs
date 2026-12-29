//! The parts of a run's definition that the Paper Trading, the practice and the QQL share
//! (kept apart so that removing one of them does not take the others' parts with it): the
//! Settings a run was created with ([`SettingsRecord`]) and the parameter values of a request
//! ([`parameter_values`]).

use qrp_dsl::{ParamValue, Settings};
use std::str::FromStr;

use qrp_engine::{Account, AddBuy, Decimal, Funding, Margin, Proceeds};

use crate::preview::Holding;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// What a run does with a BUY of an instrument it already holds (quantity-engine.md §4.9), as
/// the Settings record it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddBuyRule {
    /// A held instrument is not a candidate.
    Forbid,
    /// A held instrument is bought again from the cash left; one position per instrument.
    Merge,
    /// A held instrument is bought again as a lot of its own: the Exit is judged per lot.
    Lots,
}

impl From<AddBuyRule> for AddBuy {
    fn from(rule: AddBuyRule) -> AddBuy {
        match rule {
            AddBuyRule::Forbid => AddBuy::Forbid,
            AddBuyRule::Merge => AddBuy::Merge,
            AddBuyRule::Lots => AddBuy::Lots,
        }
    }
}

/// When the cash of a SELL buys (quantity-engine.md §4.1a), as the Settings record it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProceedsRule {
    /// From the next decision on (the rule of every run before the choice).
    #[default]
    NextDecision,
    /// At the same open: the day's BUYs are sized with what the day's SELLs are expected to
    /// bring.
    SameMorning,
}

/// The rules of the account a run trades in, as the Settings record them. A rule not written
/// is the default one.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountRecord {
    #[serde(default)]
    pub proceeds: ProceedsRule,
    /// What the BUYs are paid with (quantity-engine.md §4.1b); not written for `cash`.
    #[serde(default, skip_serializing_if = "FundingKind::is_cash")]
    pub kind: FundingKind,
    /// A margin account's terms (`kind: margin` only). `interest_rate` has no default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interest_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_margin_jpy: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term_months: Option<u32>,
    /// The most the positions may owe as a multiple of the margin (`kind: margin` only);
    /// not written for all the rate allows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_leverage: Option<f64>,
    /// Where the terms not given by the request were taken from when the run was made
    /// (quantity-engine.md §4.1c): the id of the rules, and the day they were declared as
    /// of. The terms themselves are written above, so the run does not change when the
    /// declaration does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
}

/// What an account pays its BUYs with, as the Settings record it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FundingKind {
    /// The account's own cash (every run before the choice).
    #[default]
    Cash,
    /// Every BUY is a margin purchase.
    Margin,
}

impl FundingKind {
    fn is_cash(&self) -> bool {
        *self == FundingKind::Cash
    }
}

/// The defaults of a margin account's terms (quantity-engine.md §4.1b): the exchange's least
/// margin for a new position (30%, 300,000 yen), a maintenance rate of 20% and the six
/// months of a standardized margin trade.
pub const MARGIN_RATE: f64 = 0.30;
pub const MIN_MARGIN_JPY: u64 = 300_000;
pub const MAINTENANCE_RATE: f64 = 0.20;
pub const MARGIN_TERM_MONTHS: u32 = 6;
/// The exchange's least margin for a leveraged or inverse ETF or ETN (60%).
pub const LEVERAGED_MARGIN_RATE: f64 = 0.60;

impl AccountRecord {
    /// The record with the margin terms it does not give taken from `rules`, the rules
    /// declared under the id `source` (quantity-engine.md §4.1c): a term the request gave
    /// stays, a term neither gives is left out (the defaults of §4.1b, and no interest rate).
    /// `leveraged`: the run trades leveraged or inverse ETFs, whose rate the margin rate is
    /// then. The record says where its terms came from when any did. A cash account takes
    /// nothing.
    pub fn resolved(
        mut self,
        rules: Option<&crate::providers::AccountRules>,
        source: &str,
        leveraged: bool,
    ) -> AccountRecord {
        if self.kind != FundingKind::Margin {
            self.from = None;
            return self;
        }
        let declared = rules.and_then(|rules| rules.margin);
        let mut taken = false;
        if let Some(margin) = declared {
            let rate = if leveraged {
                margin.margin_rate_leveraged
            } else {
                margin.margin_rate
            };
            if self.margin_rate.is_none() && rate.is_some() {
                self.margin_rate = rate;
                taken = true;
            }
            if self.min_margin_jpy.is_none() && margin.min_margin_jpy.is_some() {
                self.min_margin_jpy = margin.min_margin_jpy;
                taken = true;
            }
            if self.maintenance_rate.is_none() && margin.maintenance_rate.is_some() {
                self.maintenance_rate = margin.maintenance_rate;
                taken = true;
            }
            if self.interest_rate.is_none() && margin.interest_rate.is_some() {
                self.interest_rate = margin.interest_rate;
                taken = true;
            }
            if self.term_months.is_none() && margin.term_months.is_some() {
                self.term_months = margin.term_months;
                taken = true;
            }
        }
        if leveraged && self.margin_rate.is_none() {
            self.margin_rate = Some(LEVERAGED_MARGIN_RATE);
        }
        if taken {
            self.from = Some(source.to_owned());
            self.as_of = rules.and_then(|rules| rules.as_of.clone());
        } else {
            self.from = None;
            self.as_of = None;
        }
        self
    }

    /// The margin terms in full (the defaults for those not written); `None` for a cash
    /// account.
    pub fn margin_terms(&self) -> Option<(f64, u64, f64, f64, u32)> {
        (self.kind == FundingKind::Margin).then(|| {
            (
                self.margin_rate.unwrap_or(MARGIN_RATE),
                self.min_margin_jpy.unwrap_or(MIN_MARGIN_JPY),
                self.maintenance_rate.unwrap_or(MAINTENANCE_RATE),
                self.interest_rate.unwrap_or(0.0),
                self.term_months.unwrap_or(MARGIN_TERM_MONTHS),
            )
        })
    }

    /// What is wrong with the record, if anything: a margin term on a cash account, a
    /// margin account without its interest rate or with a term out of range, or one that
    /// also asks for the same morning's proceeds (its room is counted at D as it stands).
    pub fn check(&self) -> Result<(), &'static str> {
        let Some((rate, _, maintenance, interest, months)) = self.margin_terms() else {
            let none = self.interest_rate.is_none()
                && self.margin_rate.is_none()
                && self.min_margin_jpy.is_none()
                && self.maintenance_rate.is_none()
                && self.term_months.is_none()
                && self.max_leverage.is_none();
            return if none {
                Ok(())
            } else {
                Err(
                    "信用の項目（interest_rate・margin_rate・min_margin_jpy・maintenance_rate・term_months・max_leverage）は kind: \"margin\" のときだけ書けます",
                )
            };
        };
        if self.interest_rate.is_none() {
            return Err(
                "kind: \"margin\" には interest_rate（買い建ての金利。年率。例: 0.028）が要ります",
            );
        }
        if !(interest.is_finite() && (0.0..=1.0).contains(&interest)) {
            return Err("interest_rate は0以上1以下です（年率。2.8% は 0.028）");
        }
        if !(rate.is_finite() && rate > 0.0 && rate <= 1.0) {
            return Err("margin_rate は0より大きく1以下です（保証金の率。30% は 0.30）");
        }
        if !(maintenance.is_finite() && (0.0..=rate).contains(&maintenance)) {
            return Err("maintenance_rate は0以上 margin_rate 以下です（維持率。20% は 0.20）");
        }
        if !(1..=120).contains(&months) {
            return Err("term_months は1以上120以下です（返済の期限の月数）");
        }
        if self
            .max_leverage
            .is_some_and(|leverage| !(leverage.is_finite() && leverage > 0.0 && leverage <= 100.0))
        {
            return Err(
                "max_leverage は0より大きく100以下です（建玉金額 ÷ 保証金 の上限。2倍は 2.0）",
            );
        }
        if self.proceeds == ProceedsRule::SameMorning {
            return Err(
                "kind: \"margin\" と proceeds: \"same_morning\" は一緒に書けません（信用は判断日の建てられる額で数量を決めます）",
            );
        }
        Ok(())
    }
}

/// A rate or an amount of a record as the engine's decimal (its shortest decimal form).
fn decimal_of(value: f64) -> Decimal {
    Decimal::from_str(&value.to_string()).unwrap_or_default()
}

impl From<&AccountRecord> for Account {
    fn from(record: &AccountRecord) -> Account {
        Account {
            proceeds: match record.proceeds {
                ProceedsRule::NextDecision => Proceeds::NextDecision,
                ProceedsRule::SameMorning => Proceeds::SameMorning,
            },
            funding: match record.margin_terms() {
                None => Funding::Cash,
                Some((rate, min_margin, maintenance, interest, term_months)) => {
                    Funding::Margin(Margin {
                        rate: decimal_of(rate),
                        min_margin: Decimal::from(min_margin),
                        maintenance: decimal_of(maintenance),
                        interest: decimal_of(interest),
                        term_months,
                        max_leverage: record.max_leverage.map(decimal_of),
                    })
                }
            },
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct SettingsRecord {
    pub target_gross_budget_jpy: u64,
    pub minimum_purchasable_lots: u64,
    /// Whether the run withholds the tax as a withholding account does (costs.md §4). A
    /// Trading created before the option has none: it reads as off, its results unchanged.
    #[serde(default)]
    pub withholding_tax: bool,
    /// Whether the budget (the candidates' price limit) follows the Strategy's own cash
    /// instead of `target_gross_budget_jpy` (population.md rule 8). A Trading created
    /// before the option has none: it reads as off (the fixed budget), its results unchanged.
    #[serde(default)]
    pub budget_follows_cash: bool,
    /// The most instruments the run holds at once (method M, quantity-engine.md §4.8). A
    /// record without it holds no limit (the Strategy has none: strategy.md §2.1). Not with
    /// `add_buy` or `reserve_ratio`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_positions: Option<u32>,
    /// The run's own rule for a BUY of a held instrument (quantity-engine.md §4.9). A record
    /// without it (and without `reserve_ratio`) keeps the legacy rule — method M under
    /// `max_positions` or, without it, the adds of §4.1. With either set the run holds no
    /// limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_buy: Option<AddBuyRule>,
    /// The share of the equity at D a BUY of an instrument not yet held leaves unspent, in
    /// [0, 1). Absent is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserve_ratio: Option<f64>,
    /// The most one instrument may cost, in yen (quantity-engine.md §4.8b). A record without
    /// it has none, its results unchanged. Not with `add_buy` or `reserve_ratio`. Only an
    /// operation keeps one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position_budget: Option<u64>,
    /// The rules of the run's account (quantity-engine.md §4.1a). A record without it trades
    /// in the default account, its results unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_spec: Option<AccountRecord>,
}

impl SettingsRecord {
    /// The record of the saved `settings` (the fixed budget, not the run's effective one).
    pub fn new(
        settings: Settings,
        withholding_tax: bool,
        budget_follows_cash: bool,
    ) -> SettingsRecord {
        SettingsRecord {
            target_gross_budget_jpy: settings.target_gross_budget_jpy,
            minimum_purchasable_lots: settings.minimum_purchasable_lots,
            withholding_tax,
            budget_follows_cash,
            max_positions: None,
            add_buy: None,
            reserve_ratio: None,
            position_budget: None,
            account_spec: None,
        }
    }

    /// The record with the rules of the run's account (`None`, or every rule the default
    /// one: the record keeps none).
    pub fn with_account_spec(mut self, account: Option<AccountRecord>) -> Self {
        self.account_spec = account.filter(|account| *account != AccountRecord::default());
        self
    }

    /// The record with the most one instrument may cost.
    pub fn with_position_budget(mut self, position_budget: Option<u64>) -> Self {
        self.position_budget = position_budget;
        self
    }

    /// The record with the run's own holding rule.
    pub fn with_holding(mut self, add_buy: Option<AddBuyRule>, reserve_ratio: Option<f64>) -> Self {
        self.add_buy = add_buy;
        self.reserve_ratio = reserve_ratio;
        self
    }

    /// The record with the run's holding limit.
    pub fn with_max_positions(mut self, max_positions: Option<u32>) -> Self {
        self.max_positions = max_positions;
        self
    }

    /// What the run holds, as its engine takes it.
    pub fn holding(&self) -> Holding {
        Holding {
            max_positions: self.max_positions,
            position_budget: self.position_budget,
            add_buy: self.add_buy.map(AddBuy::from),
            reserve_ratio: self.reserve_ratio,
            account: self
                .account_spec
                .as_ref()
                .map(Account::from)
                .unwrap_or_default(),
        }
    }
}

impl From<SettingsRecord> for Settings {
    /// The Settings the run qualifies under: the budget follows the cash when the record says so.
    fn from(s: SettingsRecord) -> Settings {
        Settings {
            target_gross_budget_jpy: s.target_gross_budget_jpy,
            minimum_purchasable_lots: s.minimum_purchasable_lots,
        }
        .following_cash(s.budget_follows_cash)
    }
}

/// The parameter values of a request's `parameters` object: a JSON integer is an `Int`, any
/// other number a `Number`, a boolean a `Bool` (the Preview request's rule).
pub fn parameter_values(map: &Map<String, Value>) -> Option<Vec<(String, ParamValue)>> {
    map.iter()
        .map(|(name, value)| {
            let value = match value {
                Value::Bool(b) => ParamValue::Bool(*b),
                Value::Number(n) => match n.as_i64() {
                    Some(i) => ParamValue::Int(i),
                    None => ParamValue::Number(n.as_f64()?),
                },
                _ => return None,
            };
            Some((name.clone(), value))
        })
        .collect()
}

/// The record of the holding limits copied from the Strategy versions into the runs that used
/// them (`operations/` and `tradings/`, one line per run).
pub const SLOTS_COPIED_FILE: &str = "slots_copied.ndjson";

/// What copying the holding limits of the Strategy versions into the runs found
/// ([`crate::OperationStore::copy_slots`], [`crate::TradingStore::copy_slots`]).
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct SlotsCopy {
    /// The runs looked at (not deleted).
    pub runs: usize,
    /// The runs given a limit now (`(run id, max_positions)`).
    pub copied: Vec<(String, u32)>,
    /// The runs that already hold the limit their versions had.
    pub already: usize,
    /// The runs whose versions had no limit (nothing to write).
    pub unlimited: usize,
    /// The runs not written: their versions had different limits, or the run holds another
    /// limit than its versions (`run id: what`).
    pub conflicts: Vec<String>,
}

/// The limit a run holds for the versions it ran: `Ok(Some(n))` to write, `Ok(None)` for none.
/// `Err` says why the versions do not agree with each other or with `current`.
pub(crate) fn limit_of_versions(
    strategy_id: &str,
    versions: &[u32],
    current: Option<u32>,
    slots: &std::collections::HashMap<(String, u32), u32>,
) -> Result<Option<u32>, String> {
    let mut seen: Vec<(u32, Option<u32>)> = Vec::new();
    for version in versions {
        let value = slots.get(&(strategy_id.to_owned(), *version)).copied();
        if !seen.iter().any(|(v, _)| v == version) {
            seen.push((*version, value));
        }
    }
    let first = seen.first().map(|(_, value)| *value).unwrap_or(None);
    if let Some((version, value)) = seen.iter().find(|(_, value)| *value != first) {
        let show = |value: Option<u32>| value.map_or("上限なし".to_owned(), |n| n.to_string());
        let (v0, _) = seen[0];
        return Err(format!(
            "使った版の上限が食い違います（版{v0}は{}、版{version}は{}）",
            show(first),
            show(*value)
        ));
    }
    match (current, first) {
        (Some(have), Some(want)) if have != want => Err(format!(
            "運用がすでに持つ上限 {have} が、版の上限 {want} と違います"
        )),
        (Some(have), None) => Err(format!(
            "運用がすでに上限 {have} を持ちますが、版は上限を持ちません"
        )),
        _ => Ok(first),
    }
}

#[cfg(test)]
mod slots_tests {
    use super::*;
    use std::collections::HashMap;

    fn slots(rows: &[(u32, u32)]) -> HashMap<(String, u32), u32> {
        rows.iter()
            .map(|(v, n)| (("s1".to_owned(), *v), *n))
            .collect()
    }

    #[test]
    fn versions_that_agree_give_their_limit_and_none_gives_none() {
        let s = slots(&[(1, 5), (2, 5)]);
        assert_eq!(limit_of_versions("s1", &[1, 2, 1], None, &s), Ok(Some(5)));
        assert_eq!(limit_of_versions("s1", &[3], None, &s), Ok(None));
        assert_eq!(limit_of_versions("s1", &[1], Some(5), &s), Ok(Some(5)));
    }

    #[test]
    fn versions_that_disagree_or_a_different_held_limit_are_refused() {
        let s = slots(&[(1, 5), (2, 8)]);
        assert!(limit_of_versions("s1", &[1, 2], None, &s).is_err());
        // One version with a limit and one without also disagree.
        assert!(limit_of_versions("s1", &[1, 3], None, &s).is_err());
        assert!(limit_of_versions("s1", &[1], Some(6), &s).is_err());
        assert!(limit_of_versions("s1", &[3], Some(6), &s).is_err());
    }
}

#[cfg(test)]
mod account_tests {
    use super::*;

    fn record() -> SettingsRecord {
        SettingsRecord::new(
            Settings {
                target_gross_budget_jpy: 1_000_000,
                minimum_purchasable_lots: 1,
            },
            false,
            false,
        )
    }

    /// A record of the default account is written as before the account could be chosen, and
    /// a record written then reads as the default account.
    #[test]
    fn the_default_account_is_not_written_and_an_old_record_reads_as_it() {
        let usual = record().with_account_spec(Some(AccountRecord::default()));
        assert_eq!(usual, record());
        let text = serde_json::to_string(&usual).unwrap();
        assert!(!text.contains("account_spec"), "{text}");
        let read: SettingsRecord = serde_json::from_str(&text).unwrap();
        assert_eq!(read.holding().account, Account::default());

        let same = record().with_account_spec(Some(AccountRecord {
            proceeds: ProceedsRule::SameMorning,
            ..AccountRecord::default()
        }));
        let text = serde_json::to_string(&same).unwrap();
        assert!(
            text.contains(r#""account_spec":{"proceeds":"same_morning"}"#),
            "{text}"
        );
        let read: SettingsRecord = serde_json::from_str(&text).unwrap();
        assert_eq!(read.holding().account.proceeds, Proceeds::SameMorning);
        // A rule the build does not know is refused, not read as the default.
        let unknown = text.replace("same_morning", "at_once");
        assert!(serde_json::from_str::<SettingsRecord>(&unknown).is_err());
    }

    #[test]
    fn a_margin_account_is_recorded_with_the_terms_it_was_given() {
        let margin = record().with_account_spec(Some(AccountRecord {
            kind: FundingKind::Margin,
            interest_rate: Some(0.028),
            margin_rate: Some(0.6),
            ..AccountRecord::default()
        }));
        let text = serde_json::to_string(&margin).unwrap();
        assert!(
            text.contains(
                r#""account_spec":{"proceeds":"next_decision","kind":"margin","interest_rate":0.028,"margin_rate":0.6}"#
            ),
            "{text}"
        );
        let read: SettingsRecord = serde_json::from_str(&text).unwrap();
        let Funding::Margin(terms) = read.holding().account.funding else {
            panic!("a margin account");
        };
        assert_eq!(terms.rate.to_string(), "0.6");
        assert_eq!(terms.interest.to_string(), "0.028");
        // The terms not written are the defaults.
        assert_eq!(terms.min_margin.to_string(), "300000");
        assert_eq!(terms.maintenance.to_string(), "0.2");
        assert_eq!(terms.term_months, 6);
        assert!(margin.account_spec.unwrap().check().is_ok());
    }
}
