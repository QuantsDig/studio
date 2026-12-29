//! The timely disclosures of the listed issuers (適時開示, docs/spec/data.md §4.27): per issuer
//! the disclosures of the exchange, each with the day and time it was made public, its title,
//! its status (new, revised, deleted) and the items it carries. Kept as the declared relation
//! [`DISCLOSURES_RELATION`] (§4.23): the Data Plane's format does not change, rows are only
//! added, and a decision made at an instant reads what had been fetched by then.
//!
//! The source keeps no history of a disclosure: a revision or a deletion of the same number
//! replaces what it lists (and one of an earlier day is not announced again). So what a
//! decision could read has to be written down as it is fetched, day by day, and that is what
//! this relation is: the same disclosure with other content is another row, a deletion is a
//! row of its own (status `delete`), and the same answer received again adds nothing.
//!
//! No value of the source is kept in this repository: the tests build their answers from
//! made-up disclosures.

use crate::declared::{
    Availability, Declaration, DeclaredField, DeclaredRow, FieldKind, FieldValue, PeriodKind,
};
use crate::jquants::DisclosureRecord;

/// The relation's name.
pub const DISCLOSURES_RELATION: &str = "jquants.disclosures.v1";

/// The value fields, in this order: the disclosure number, the revision number (when the
/// source gives one), the status (`new`, `revision`, `delete`), the title, the item codes
/// and the document kinds (each joined by `,`).
pub const DISCLOSURES_FIELDS: [&str; 6] = ["disc_no", "rev_no", "status", "title", "items", "docs"];

const DAY_MICROS: i64 = 86_400_000_000;
const MINUTE_MICROS: i64 = 60_000_000;
/// JST is nine hours ahead of UTC.
const JST_MICROS: i64 = 9 * 3_600 * 1_000_000;

/// How a response was asked for, which decides from when its rows may be read
/// (docs/spec/data.md §4.23).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Intake {
    /// The daily fetch: a row is readable from the later of its day and time and the moment
    /// it was received (a disclosure that reaches this machine a day late was not known on
    /// the day).
    Daily,
    /// A past period asked for at once: a row is readable from its own day and time (a row
    /// without a time is not readable). The rows are added on days that are already past, so
    /// they are told as such (§4.23's `rewritten_from` is not counted until an expression
    /// reads this relation).
    History,
}

pub fn disclosures_declaration() -> Declaration {
    let text = |name: &str, kind: FieldKind| DeclaredField {
        name: name.to_owned(),
        kind,
        unit: None,
    };
    Declaration {
        provider: "jquants".to_owned(),
        dataset: "disclosures".to_owned(),
        schema_version: 1,
        entity: "instrument".to_owned(),
        period: PeriodKind::Time,
        fields: vec![
            text("disc_no", FieldKind::Text),
            text("rev_no", FieldKind::Integer),
            text("status", FieldKind::Text),
            text("title", FieldKind::Text),
            text("items", FieldKind::Text),
            text("docs", FieldKind::Text),
        ],
        availability: Availability::Instant,
        sealed: true,
    }
}

/// The instant a disclosure was made public (UTC microseconds), when the source gives the
/// time; and the instant its `period` stands at.
///
/// `period` has to tell two disclosures of one issuer apart (several are made in one minute:
/// a statement and the revision of a forecast), and the same disclosure with new content has
/// to land on the same `period` (it is then a new row of it, not another disclosure). So it
/// is the published minute (or the start of the day, JST, when the source gives no time) plus
/// the disclosure number's remainder of one minute in microseconds: not a time, only a key
/// that sorts by the published minute. The time to read is `published_at`.
fn instants(record: &DisclosureRecord) -> (Option<i64>, i64) {
    let day_start = i64::from(record.date.0) * DAY_MICROS - JST_MICROS;
    let minute_start = day_start + i64::from(record.minute.unwrap_or(0)) * MINUTE_MICROS;
    let number: i64 = record.number.parse().unwrap_or(0);
    let period = minute_start + number.rem_euclid(MINUTE_MICROS);
    let published_at = record.minute.map(|_| minute_start);
    (published_at, period)
}

/// The rows of `records`, received at `fetched_at` (UTC microseconds), as batch `batch`, in
/// the order of the day and time they were made public.
pub(crate) fn rows(
    mut records: Vec<DisclosureRecord>,
    fetched_at: i64,
    intake: Intake,
    batch: u64,
) -> Vec<DeclaredRow> {
    records.sort_by(|a, b| (a.date, a.minute, &a.number).cmp(&(b.date, b.minute, &b.number)));
    records
        .into_iter()
        .map(|record| {
            let (published_at, period) = instants(&record);
            let usable_from = match (intake, published_at) {
                (Intake::Daily, Some(at)) => Some(at.max(fetched_at)),
                (Intake::Daily, None) => Some(fetched_at),
                (Intake::History, at) => at,
            };
            DeclaredRow {
                entity: record.instrument_id,
                period,
                period_end: None,
                published_at,
                fetched_at,
                batch,
                usable_from,
                fields: vec![
                    Some(FieldValue::Text(record.number)),
                    record.revision.map(FieldValue::Integer),
                    Some(FieldValue::Text(record.status.name().to_owned())),
                    Some(FieldValue::Text(record.title)),
                    Some(FieldValue::Text(record.items.join(","))),
                    Some(FieldValue::Text(record.docs.join(","))),
                ],
            }
        })
        .collect()
}

/// Whether two different disclosures would stand at one `period` of one issuer: among `rows`
/// themselves, among `staged` (rows an earlier call of the same ingest staged), or against a
/// row the published view already holds. The `period` is a key that tells disclosures apart
/// (see `instants`); where it does not, the later row would read as the earlier one said again
/// and the earlier disclosure would be hidden without a word, so the answer is refused
/// instead. A disclosure given again, or with new content, has the same number and is no
/// collision.
pub(crate) fn key_collision(
    rows: &[DeclaredRow],
    staged: &[DeclaredRow],
    held: Option<crate::declared::Declared<'_>>,
) -> bool {
    use std::collections::HashMap;
    let number = |row: &DeclaredRow| match row.fields.first() {
        Some(Some(FieldValue::Text(text))) => text.clone(),
        _ => String::new(),
    };
    let mut seen: HashMap<(&str, i64), String> = HashMap::new();
    for row in staged.iter().chain(rows) {
        let this = number(row);
        if let Some(earlier) = seen.insert((row.entity.as_str(), row.period), this.clone())
            && earlier != this
        {
            return true;
        }
    }
    let Some(held) = held else { return false };
    let mut issuers: Vec<&str> = rows.iter().map(|row| row.entity.as_str()).collect();
    issuers.sort_unstable();
    issuers.dedup();
    for issuer in issuers {
        for chunk in held.entity(issuer) {
            for i in 0..chunk.len() {
                let Some((_, number)) = seen
                    .get_key_value(&(issuer, chunk.period(i)))
                    .map(|(k, v)| (k, v.as_str()))
                else {
                    continue;
                };
                if !matches!(chunk.value(0, i), Some(FieldValue::Text(text)) if text == number) {
                    return true;
                }
            }
        }
    }
    false
}
