//! The trading unit of the instruments that do not trade in the market's usual unit
//! (docs/spec/data.md §4.25): shares per lot from a day on, as rows a person gives
//! (a CSV of `code,from,shares`) and the Data Plane keeps as the declared relation
//! [`LOT_SIZE_RELATION`] (§4.23).
//!
//! Rows are only added. The latest row of a code and a day says the unit from that day; a
//! row without shares takes the code back to the usual unit from that day. An instrument
//! without a row trades in the usual unit, so an empty relation changes nothing.
//!
//! Under the relation lies the table a build carries ([`bundled_lot_sizes`]): rows of the
//! same form, read where a person has told nothing of a code. It is never written into the
//! Data Plane.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::declared::{
    Availability, Declaration, DeclaredField, DeclaredRow, FieldKind, FieldValue, PeriodKind,
};
use crate::error::Result;
use crate::{DataPlane, Date, Publication, View};

/// The relation's name. The unit is the exchange's fact of the instrument, so it is under
/// the exchange's source id whoever typed the rows.
pub const LOT_SIZE_RELATION: &str = "jpx.lot_size.v1";

/// The most rows one file gives (a bound on the memory of an ingestion).
pub const LOT_SIZE_ROWS_MAX: usize = 20_000;

/// The most shares a lot has.
pub const LOT_SIZE_SHARES_MAX: u64 = 1_000_000;

/// The unit of `code` from `from` on: `shares` per lot, or the usual unit again (`None`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LotSize {
    pub code: String,
    pub from: Date,
    pub shares: Option<u64>,
}

/// Who says the unit of an instrument: a person's row in the Data Plane, or the table the
/// build carries.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LotSource {
    Person,
    Bundled,
}

/// The table the build carries (`reference/lot-sizes.csv` of the repository, the form of
/// [`parse_lot_sizes`]): the instruments known not to trade in the usual unit, kept and
/// checked outside this repository and copied in when a release is made.
const BUNDLED: &str = include_str!("../../../reference/lot-sizes.csv");

/// The rows of the table the build carries, in (code, day) order (at most
/// [`LOT_SIZE_ROWS_MAX`], read once).
pub fn bundled_lot_sizes() -> &'static [LotSize] {
    static ROWS: OnceLock<Vec<LotSize>> = OnceLock::new();
    ROWS.get_or_init(|| {
        // A table that does not read carries nothing (a test keeps it readable).
        let mut rows = parse_lot_sizes(BUNDLED).unwrap_or_default();
        rows.sort_by(|a, b| (&a.code, a.from).cmp(&(&b.code, b.from)));
        rows
    })
}

/// What [`add_lot_sizes`] did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LotSizesAdded {
    /// The rows added.
    pub added: usize,
    /// The rows that said what the relation already says.
    pub same: usize,
}

pub fn lot_size_declaration() -> Declaration {
    Declaration {
        provider: "jpx".to_owned(),
        dataset: "lot_size".to_owned(),
        schema_version: 1,
        entity: "instrument".to_owned(),
        period: PeriodKind::Date,
        fields: vec![DeclaredField {
            name: "shares".to_owned(),
            kind: FieldKind::Integer,
            unit: Some("shares_per_lot".to_owned()),
        }],
        availability: Availability::Instant,
        sealed: false,
    }
}

fn is_code(text: &str) -> bool {
    text.len() == 4
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
}

/// The rows of a CSV whose first line is `code,from,shares`: a 4-character code, a day
/// (`YYYY-MM-DD`) and the shares per lot (1 to [`LOT_SIZE_SHARES_MAX`]; empty takes the code
/// back to the usual unit). A code and a day are told once.
pub fn parse_lot_sizes(text: &str) -> std::result::Result<Vec<LotSize>, String> {
    let mut lines = text
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .enumerate();
    let header = lines
        .next()
        .map(|(_, line)| line.trim_start_matches('\u{feff}'));
    if header != Some("code,from,shares") {
        return Err("1行目は code,from,shares にしてください".to_owned());
    }
    let mut seen = BTreeMap::new();
    let mut rows = Vec::new();
    for (at, line) in lines {
        let n = at + 1;
        if line.trim().is_empty() {
            continue;
        }
        if rows.len() == LOT_SIZE_ROWS_MAX {
            return Err(format!("行が多すぎます（{LOT_SIZE_ROWS_MAX} 行まで）"));
        }
        let cells: Vec<&str> = line.split(',').map(str::trim).collect();
        let [code, from, shares] = cells[..] else {
            return Err(format!("{n}行目: 欄は code,from,shares の3つです"));
        };
        if !is_code(code) {
            return Err(format!(
                "{n}行目: 銘柄コードは4文字（数字と英大文字）です: {code}"
            ));
        }
        let Some(from) = Date::parse(from) else {
            return Err(format!("{n}行目: 日付は YYYY-MM-DD です: {from}"));
        };
        let shares = if shares.is_empty() {
            None
        } else {
            match shares.parse::<u64>() {
                Ok(shares) if (1..=LOT_SIZE_SHARES_MAX).contains(&shares) => Some(shares),
                _ => {
                    return Err(format!(
                        "{n}行目: 売買単位は 1 から {LOT_SIZE_SHARES_MAX} の整数です（空は既定に戻す）: {shares}"
                    ));
                }
            }
        };
        if let Some(first) = seen.insert((code.to_owned(), from), n) {
            return Err(format!(
                "{n}行目: {code} の {from} は {first}行目にもあります"
            ));
        }
        rows.push(LotSize {
            code: code.to_owned(),
            from,
            shares,
        });
    }
    Ok(rows)
}

/// The latest row of each code and day, by (code, day), with the batch that brought it.
fn latest(view: &View) -> BTreeMap<(String, Date), (u64, Option<u64>)> {
    let mut out: BTreeMap<(String, Date), (u64, Option<u64>)> = BTreeMap::new();
    let Some(declared) = view.declared(LOT_SIZE_RELATION) else {
        return out;
    };
    for chunk in declared.all() {
        for i in 0..chunk.len() {
            let Ok(day) = i32::try_from(chunk.period(i)) else {
                continue;
            };
            let shares = match chunk.value(0, i) {
                Some(FieldValue::Integer(shares)) => u64::try_from(shares).ok(),
                _ => None,
            };
            let key = (chunk.entity(i).to_owned(), Date(day));
            let batch = chunk.batch(i);
            match out.get(&key) {
                Some((held, _)) if *held > batch => {}
                _ => {
                    out.insert(key, (batch, shares));
                }
            }
        }
    }
    out
}

/// What the relation says: the latest row of each code and day, in (code, day) order.
pub fn lot_sizes(view: &View) -> Vec<LotSize> {
    latest(view)
        .into_iter()
        .map(|((code, from), (_, shares))| LotSize { code, from, shares })
        .collect()
}

/// The row in force on `day` of each code of `rows` (in (code, day) order): the one of the
/// latest day up to `day`; `None` shares say the usual unit.
fn in_force(rows: &[LotSize], day: Date) -> BTreeMap<&str, Option<u64>> {
    let mut out = BTreeMap::new();
    for row in rows.iter().filter(|row| row.from <= day) {
        out.insert(row.code.as_str(), row.shares);
    }
    out
}

/// What is said on `day` of each code either layer has a row in force of, in code order: a
/// person's row (`own`) stands over the build's table (`base`) whatever it says, the usual
/// unit (`None`) too.
fn layered(base: &[LotSize], own: &[LotSize], day: Date) -> Vec<(String, Option<u64>, LotSource)> {
    let mut said: BTreeMap<&str, (Option<u64>, LotSource)> = in_force(base, day)
        .into_iter()
        .map(|(code, shares)| (code, (shares, LotSource::Bundled)))
        .collect();
    for (code, shares) in in_force(own, day) {
        said.insert(code, (shares, LotSource::Person));
    }
    said.into_iter()
        .map(|(code, (shares, source))| (code.to_owned(), shares, source))
        .collect()
}

/// What is said on `day` of each code with a row in force, in code order, and who says it:
/// the view's relation over the table the build carries. `None` shares say the usual unit.
pub fn lot_units_on(view: &View, day: Date) -> Vec<(String, Option<u64>, LotSource)> {
    layered(bundled_lot_sizes(), &lot_sizes(view), day)
}

/// The unit in force on `day` of each code that has one other than the usual unit, in code
/// order ([`lot_units_on`]).
pub fn lot_sizes_on(view: &View, day: Date) -> Vec<(String, u64)> {
    lot_units_on(view, day)
        .into_iter()
        .filter_map(|(code, shares, _)| Some((code, shares?)))
        .collect()
}

/// Adds the rows that say something the relation does not say yet, in one publish.
/// `fetched_at` is now (UTC microseconds).
pub fn add_lot_sizes(
    plane: &DataPlane,
    rows: &[LotSize],
    fetched_at: i64,
) -> Result<LotSizesAdded> {
    let view = plane.open_view()?;
    let held = latest(&view);
    let batch = held
        .values()
        .map(|(batch, _)| *batch)
        .max()
        .map_or(1, |b| b + 1);
    let new: Vec<DeclaredRow> = rows
        .iter()
        .filter(|row| {
            held.get(&(row.code.clone(), row.from))
                .is_none_or(|(_, shares)| *shares != row.shares)
        })
        .map(|row| DeclaredRow {
            entity: row.code.clone(),
            period: i64::from(row.from.0),
            period_end: None,
            published_at: None,
            fetched_at,
            batch,
            usable_from: Some(fetched_at),
            fields: vec![row.shares.map(|shares| FieldValue::Integer(shares as i64))],
        })
        .collect();
    let same = rows.len() - new.len();
    if new.is_empty() {
        return Ok(LotSizesAdded { added: 0, same });
    }
    let given = new.len();
    let mut ingest = plane.ingest()?;
    let staged = ingest.add_declared(&lot_size_declaration(), new)?;
    match ingest.publish()? {
        Publication::Unchanged | Publication::Published { .. } => {}
    }
    Ok(LotSizesAdded {
        added: staged.added,
        same: same + (given - staged.added),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    /// The table the build carries reads as a file a person gives does (a table that did
    /// not read would carry nothing, silently).
    #[test]
    fn the_table_the_build_carries_reads() {
        let rows = parse_lot_sizes(BUNDLED).unwrap();
        assert_eq!(bundled_lot_sizes().len(), rows.len());
        assert!(
            bundled_lot_sizes()
                .windows(2)
                .all(|pair| (&pair[0].code, pair[0].from) < (&pair[1].code, pair[1].from))
        );
    }

    /// A person's row stands over the build's table for its code, the usual unit too; the
    /// table says the rest, each from its day on.
    #[test]
    fn a_persons_row_stands_over_the_table_the_build_carries() {
        let base = [
            row("1357", "1970-01-01", Some(1)),
            row("1570", "1970-01-01", Some(1)),
            row("1570", "2025-01-06", Some(10)),
            row("2516", "1970-01-01", Some(10)),
            row("2516", "2025-01-06", None),
            row("9999", "2030-01-01", Some(5)),
        ];
        let own = [
            row("1357", "2024-12-16", None),
            row("1570", "2026-01-05", Some(2)),
        ];
        let on = |text: &str| layered(&base, &own, day(text));
        let said = |code: &str, shares: Option<u64>, source| (code.to_owned(), shares, source);
        assert_eq!(
            on("2024-12-13"),
            [
                said("1357", Some(1), LotSource::Bundled),
                said("1570", Some(1), LotSource::Bundled),
                said("2516", Some(10), LotSource::Bundled),
            ]
        );
        assert_eq!(
            on("2025-06-02"),
            [
                said("1357", None, LotSource::Person),
                said("1570", Some(10), LotSource::Bundled),
                said("2516", None, LotSource::Bundled),
            ]
        );
        assert_eq!(
            on("2026-01-05")[1],
            said("1570", Some(2), LotSource::Person)
        );
        assert!(layered(&[], &[], day("2026-01-05")).is_empty());
    }

    fn row(code: &str, from: &str, shares: Option<u64>) -> LotSize {
        LotSize {
            code: code.to_owned(),
            from: day(from),
            shares,
        }
    }

    #[test]
    fn a_file_is_rows_of_code_day_and_shares() {
        let rows = parse_lot_sizes(
            "\u{feff}code,from,shares\r\n1570,2021-01-04,1\r\n\r\n130A, 2024-03-01 ,10\n1357,2024-12-16,\n",
        )
        .unwrap();
        assert_eq!(
            rows,
            [
                row("1570", "2021-01-04", Some(1)),
                row("130A", "2024-03-01", Some(10)),
                row("1357", "2024-12-16", None),
            ]
        );
    }

    #[test]
    fn a_line_that_cannot_be_read_is_told_with_its_number() {
        for (text, told) in [
            ("code,shares\n", "1行目"),
            ("code,from,shares\n157,2021-01-04,1\n", "2行目: 銘柄コード"),
            ("code,from,shares\n1570,2021/01/04,1\n", "2行目: 日付"),
            ("code,from,shares\n1570,2021-01-04,0\n", "2行目: 売買単位"),
            ("code,from,shares\n1570,2021-01-04,1.5\n", "2行目: 売買単位"),
            ("code,from,shares\n1570,2021-01-04\n", "2行目: 欄"),
            (
                "code,from,shares\n1570,2021-01-04,1\n1570,2021-01-04,10\n",
                "3行目: 1570 の 2021-01-04 は 2行目",
            ),
        ] {
            let error = parse_lot_sizes(text).unwrap_err();
            assert!(error.contains(told), "{error}");
        }
    }

    #[test]
    fn the_rows_are_kept_and_the_latest_of_a_code_and_day_is_read() {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        assert!(lot_sizes(&plane.open_view().unwrap()).is_empty());
        let first = [
            row("1570", "2021-01-04", Some(1)),
            row("1306", "2021-01-04", Some(100)),
            row("1306", "2024-06-03", Some(10)),
        ];
        assert_eq!(
            add_lot_sizes(&plane, &first, 1_000).unwrap(),
            LotSizesAdded { added: 3, same: 0 }
        );
        // The same rows again add nothing.
        assert_eq!(
            add_lot_sizes(&plane, &first, 2_000).unwrap(),
            LotSizesAdded { added: 0, same: 3 }
        );
        let view = plane.open_view().unwrap();
        assert_eq!(lot_sizes(&view).len(), 3);
        assert_eq!(
            lot_sizes_on(&view, day("2024-05-31")),
            [("1306".to_owned(), 100), ("1570".to_owned(), 1)]
        );
        assert_eq!(
            lot_sizes_on(&view, day("2024-06-03")),
            [("1306".to_owned(), 10), ("1570".to_owned(), 1)]
        );
        assert!(lot_sizes_on(&view, day("2020-12-31")).is_empty());

        // A later row of the same code and day says it again; one without shares takes the
        // code back to the usual unit.
        let second = [
            row("1570", "2021-01-04", None),
            row("1306", "2024-06-03", Some(1)),
        ];
        assert_eq!(
            add_lot_sizes(&plane, &second, 3_000).unwrap(),
            LotSizesAdded { added: 2, same: 0 }
        );
        let view = plane.open_view().unwrap();
        assert_eq!(
            lot_sizes(&view),
            [
                row("1306", "2021-01-04", Some(100)),
                row("1306", "2024-06-03", Some(1)),
                row("1570", "2021-01-04", None),
            ]
        );
        assert_eq!(
            lot_sizes_on(&view, day("2026-12-11")),
            [("1306".to_owned(), 1)]
        );
    }
}
