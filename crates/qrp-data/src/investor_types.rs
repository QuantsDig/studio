//! The weekly trading by type of investor (投資部門別売買状況, docs/spec/data.md §4.26): per
//! market section and week, what each type of investor sold and bought, as J-Quants
//! publishes it (`equities/investor-types`). Kept as the declared relation
//! [`INVESTOR_TYPES_RELATION`] (§4.23): the Data Plane's format does not change, and a
//! query reads it as any declared series, from the day after it was published.
//!
//! A week published again (a correction) is another row under its own day published, so
//! what was readable on a day stays what it was.

use crate::Date;
use crate::declared::{
    Availability, Declaration, DeclaredField, DeclaredRow, FieldKind, FieldValue, PeriodKind,
};
use crate::jquants::InvestorTypesRecord;

/// The relation's name.
pub const INVESTOR_TYPES_RELATION: &str = "jquants.investor_types.v1";

/// The value fields, in the source's order: per type of investor its sales, purchases,
/// their total and their balance (purchases less sales), in thousands of yen.
pub const INVESTOR_TYPES_FIELDS: [&str; 52] = [
    "proprietary_sell",
    "proprietary_buy",
    "proprietary_total",
    "proprietary_balance",
    "brokerage_sell",
    "brokerage_buy",
    "brokerage_total",
    "brokerage_balance",
    "total_sell",
    "total_buy",
    "total_total",
    "total_balance",
    "individuals_sell",
    "individuals_buy",
    "individuals_total",
    "individuals_balance",
    "foreigners_sell",
    "foreigners_buy",
    "foreigners_total",
    "foreigners_balance",
    "securities_cos_sell",
    "securities_cos_buy",
    "securities_cos_total",
    "securities_cos_balance",
    "investment_trusts_sell",
    "investment_trusts_buy",
    "investment_trusts_total",
    "investment_trusts_balance",
    "business_cos_sell",
    "business_cos_buy",
    "business_cos_total",
    "business_cos_balance",
    "other_cos_sell",
    "other_cos_buy",
    "other_cos_total",
    "other_cos_balance",
    "insurance_cos_sell",
    "insurance_cos_buy",
    "insurance_cos_total",
    "insurance_cos_balance",
    "banks_sell",
    "banks_buy",
    "banks_total",
    "banks_balance",
    "trust_banks_sell",
    "trust_banks_buy",
    "trust_banks_total",
    "trust_banks_balance",
    "other_financials_sell",
    "other_financials_buy",
    "other_financials_total",
    "other_financials_balance",
];

/// The time of a day the exchange publishes the week at (16:30 JST), as UTC microseconds
/// after the day's start. The source tells the day only.
const PUBLISHED_AT: i64 = (7 * 60 + 30) * 60 * 1_000_000;
const DAY_MICROS: i64 = 86_400_000_000;

pub fn investor_types_declaration() -> Declaration {
    Declaration {
        provider: "jquants".to_owned(),
        dataset: "investor_types".to_owned(),
        schema_version: 1,
        entity: "market".to_owned(),
        period: PeriodKind::Date,
        fields: INVESTOR_TYPES_FIELDS
            .iter()
            .map(|name| DeclaredField {
                name: (*name).to_owned(),
                kind: FieldKind::Decimal,
                unit: Some("thousand_jpy".to_owned()),
            })
            .collect(),
        availability: Availability::NextDay,
        sealed: true,
    }
}

/// The rows of `records`, received at `fetched_at` (UTC microseconds) on `today`, as batch
/// `batch`, in the order they became readable. A row published before `today` is readable
/// from when it was published (the source says the day; a late fetch does not move it);
/// one published on `today` or later is readable from the later of that and `fetched_at`.
pub(crate) fn rows(
    mut records: Vec<InvestorTypesRecord>,
    fetched_at: i64,
    today: Date,
    batch: u64,
) -> Vec<DeclaredRow> {
    records.sort_by(|a, b| {
        (a.published, &a.section, a.start).cmp(&(b.published, &b.section, b.start))
    });
    records
        .into_iter()
        .map(|record| {
            let published_at = i64::from(record.published.0) * DAY_MICROS + PUBLISHED_AT;
            let usable_from = if record.published < today {
                published_at
            } else {
                published_at.max(fetched_at)
            };
            DeclaredRow {
                entity: record.section,
                period: i64::from(record.start.0),
                period_end: Some(i64::from(record.end.0)),
                published_at: Some(published_at),
                fetched_at,
                batch,
                usable_from: Some(usable_from),
                fields: record
                    .values
                    .into_iter()
                    .map(|value| value.map(FieldValue::Decimal))
                    .collect(),
            }
        })
        .collect()
}
