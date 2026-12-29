//! The ECB's euro foreign exchange reference rates, kept beside the Data Plane as one text
//! file (`<data_root>/series/fx_ref_ecb.csv`, docs/spec/data.md §4.20): it is no relation, so
//! the Data Plane's format does not know it, and removing the file removes the rates.
//!
//! A row says what one euro was in each currency on `date` (one value a day, set around
//! 14:10 CET and published around 16:00 CET; an empty cell: none told), and `known`, the
//! first day (UTC) a reader may use the row. A reader at a day reads, per date, the row
//! known by then that became known last. Rows are only added: a value told differently
//! later is a further row of the same date, so a reading of a past day does not change.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::Date;
use crate::policy_rate::Known;

/// One row of the file: the values of [`FxReference::currencies`], in that order.
#[derive(Clone, PartialEq, Debug)]
pub struct ReferenceRow {
    pub date: Date,
    /// The first day (UTC) the row may be read.
    pub known: Date,
    /// The currency's amount for one euro; `None`: not told for the date.
    pub per_eur: Vec<Option<f64>>,
}

/// A date's row an import was given: per column of the file the value, and the day known the
/// row carries, if any.
type Given = (Vec<(usize, Option<f64>)>, Option<Date>);

/// What an import did.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ReferenceImported {
    /// Rows added for dates the file did not tell of.
    pub added: usize,
    /// Rows added for dates it told of with another value of a currency given.
    pub changed: usize,
    /// Rows given that the file already told.
    pub already: usize,
}

/// The reference rates of a data root.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct FxReference {
    currencies: Vec<String>,
    /// By date and then by the day known.
    rows: Vec<ReferenceRow>,
}

impl FxReference {
    /// The file of `data_root`.
    pub fn path(data_root: &Path) -> PathBuf {
        data_root.join("series").join("fx_ref_ecb.csv")
    }

    /// The rates of `data_root`; none when the file is not there.
    pub fn open(data_root: &Path) -> io::Result<FxReference> {
        match crate::fsys::read_replaced_to_string(&FxReference::path(data_root)) {
            Ok(text) => FxReference::parse(&text)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(FxReference::default()),
            Err(error) => Err(error),
        }
    }

    /// The file's text as rates (`date,known,<currency>,…`, one heading line).
    pub fn parse(text: &str) -> Result<FxReference, String> {
        let mut lines = text.lines();
        let heading: Vec<&str> = lines
            .next()
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .collect();
        let ["date", "known", currencies @ ..] = &heading[..] else {
            return Err("fx_ref_ecb.csv の見出しが date,known,通貨… ではありません".into());
        };
        if let Some(other) = currencies.iter().find(|name| !is_currency(name)) {
            return Err(format!(
                "fx_ref_ecb.csv の見出しの通貨が読めません（{other}）"
            ));
        }
        let mut reference = FxReference {
            currencies: currencies.iter().map(|name| (*name).to_owned()).collect(),
            rows: Vec::new(),
        };
        for (number, line) in lines.enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let bad = || {
                format!(
                    "fx_ref_ecb.csv の {} 行目が読めません（{}）",
                    number + 2,
                    cut(line)
                )
            };
            let cells: Vec<&str> = line.split(',').map(str::trim).collect();
            if cells.len() != reference.currencies.len() + 2 {
                return Err(bad());
            }
            let per_eur = cells[2..]
                .iter()
                .map(|cell| value_of(cell))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(bad)?;
            reference.rows.push(ReferenceRow {
                date: Date::parse(cells[0]).ok_or_else(bad)?,
                known: Date::parse(cells[1]).ok_or_else(bad)?,
                per_eur,
            });
        }
        reference.rows.sort_by_key(|row| (row.date, row.known));
        Ok(reference)
    }

    /// The file's text.
    pub fn text(&self) -> String {
        let mut text = String::from("date,known");
        for currency in &self.currencies {
            text.push(',');
            text.push_str(currency);
        }
        text.push('\n');
        for row in &self.rows {
            text.push_str(&format!("{},{}", row.date, row.known));
            for value in &row.per_eur {
                text.push(',');
                if let Some(value) = value {
                    text.push_str(&value.to_string());
                }
            }
            text.push('\n');
        }
        text
    }

    /// Writes the file of `data_root` whole (beside it, then renamed onto it).
    pub fn write(&self, data_root: &Path) -> io::Result<()> {
        let path = FxReference::path(data_root);
        std::fs::create_dir_all(path.parent().expect("a file in series/"))?;
        crate::store::write_atomically(&path, self.text().as_bytes())
    }

    /// Adds the rows of `text` the rates do not tell yet, known as `known` says. `text` is
    /// the ECB's `eurofxref-hist.csv` or `eurofxref.csv` (a heading `Date,USD,JPY,…` with an
    /// empty last cell, a date as `YYYY-MM-DD` or `D Month YYYY`, `N/A` for a value not
    /// told) or the file's own form. A date is compared by the currencies the text gives:
    /// a currency it does not give keeps what the file told, and one it gives as not told
    /// is not told from then on.
    pub fn import(&mut self, text: &str, known: Known) -> Result<ReferenceImported, String> {
        let mut lines = text.lines();
        let heading: Vec<&str> = lines
            .next()
            .map(|line| line.trim_start_matches('\u{feff}'))
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .collect();
        if !heading
            .first()
            .is_some_and(|h| h.eq_ignore_ascii_case("date"))
        {
            return Err(
                "見出しの行が Date で始まっていません（ECB の eurofxref-hist.csv を渡します）"
                    .into(),
            );
        }
        let own_known = heading.iter().position(|h| *h == "known");
        // The column of each currency given; an empty heading cell (the ECB ends each line
        // with a comma) is no column.
        let mut columns: Vec<(usize, usize)> = Vec::new();
        for (at, name) in heading.iter().enumerate().skip(1) {
            if name.is_empty() || Some(at) == own_known {
                continue;
            }
            if !is_currency(name) {
                return Err(format!("見出しの通貨が読めません（{name}）"));
            }
            let position = match self.currencies.iter().position(|c| c == name) {
                Some(position) => position,
                None => {
                    self.currencies.push((*name).to_owned());
                    for row in &mut self.rows {
                        row.per_eur.push(None);
                    }
                    self.currencies.len() - 1
                }
            };
            columns.push((at, position));
        }
        if columns.is_empty() {
            return Err("見出しの行に通貨がありません".into());
        }
        let mut given: BTreeMap<Date, Given> = BTreeMap::new();
        for (number, line) in lines.enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let bad = || format!("{} 行目が読めません（{}）", number + 2, cut(line));
            let cells: Vec<&str> = line.split(',').map(str::trim).collect();
            let date = cells
                .first()
                .and_then(|cell| date_of(cell))
                .ok_or_else(bad)?;
            let mut values = Vec::with_capacity(columns.len());
            for (at, position) in &columns {
                let cell = cells.get(*at).copied().unwrap_or("");
                values.push((*position, value_of(cell).ok_or_else(bad)?));
            }
            let told = match own_known.and_then(|at| cells.get(at)) {
                Some(day) if !day.is_empty() => Some(Date::parse(day).ok_or_else(bad)?),
                _ => None,
            };
            if given.insert(date, (values, told)).is_some() {
                return Err(format!("{date} の行が2つあります"));
            }
        }
        let mut imported = ReferenceImported::default();
        for (date, (values, told)) in given {
            // What the rows kept so far say of `date`, read with every row known.
            let before = self.rows.iter().rfind(|row| row.date == date);
            let mut per_eur = before.map_or_else(
                || vec![None; self.currencies.len()],
                |row| row.per_eur.clone(),
            );
            for (position, value) in values {
                per_eur[position] = value;
            }
            match before {
                Some(row) if same(&row.per_eur, &per_eur) => {
                    imported.already += 1;
                    continue;
                }
                Some(_) => imported.changed += 1,
                None => imported.added += 1,
            }
            let known = known.of(date, told);
            // A row of a date already told is read after the ones before it.
            let known = before.map_or(known, |row| known.max(row.known));
            self.rows.push(ReferenceRow {
                date,
                known,
                per_eur,
            });
        }
        self.rows.sort_by_key(|row| (row.date, row.known));
        Ok(imported)
    }

    /// The rates of `rows`, whose values are those of `currencies` in that order.
    pub(crate) fn from_rows(currencies: Vec<String>, mut rows: Vec<ReferenceRow>) -> Self {
        rows.sort_by_key(|row| (row.date, row.known));
        FxReference { currencies, rows }
    }

    /// The currencies the file has a column of, in the file's order.
    pub fn currencies(&self) -> &[String] {
        &self.currencies
    }

    /// The rows, by date and then by the day known.
    pub fn rows(&self) -> &[ReferenceRow] {
        &self.rows
    }

    /// The latest date a row tells of.
    pub fn through(&self) -> Option<Date> {
        self.rows.last().map(|row| row.date)
    }

    /// What one euro was in `currency` per date, as a reader at `day` (UTC) reads it: per
    /// date, the row known by `day` that became known last; dates without a value are left
    /// out. By date. `EUR` is 1 on every date a row is read of.
    pub fn per_eur(&self, currency: &str, day: Date) -> Vec<(Date, f64)> {
        let position = self.currencies.iter().position(|c| c == currency);
        if position.is_none() && currency != "EUR" {
            return Vec::new();
        }
        let mut series: Vec<(Date, Option<f64>)> = Vec::new();
        for row in self.rows.iter().filter(|row| row.known <= day) {
            let value = position.map_or(Some(1.0), |at| row.per_eur[at]);
            match series.last_mut() {
                Some((date, told)) if *date == row.date => *told = value,
                _ => series.push((row.date, value)),
            }
        }
        series
            .into_iter()
            .filter_map(|(date, value)| value.map(|value| (date, value)))
            .collect()
    }

    /// The rate of a pair (`USD_JPY`: yen for one dollar) per date, as a reader at `day`
    /// reads it: the quote currency's amount for one euro over the base currency's, on the
    /// dates both are told. A cross made of two rates set at one moment: not a rate anyone
    /// dealt at.
    pub fn pair(&self, base: &str, quote: &str, day: Date) -> Vec<(Date, f64)> {
        let base = self.per_eur(base, day);
        let quote = self.per_eur(quote, day);
        let mut rates = Vec::with_capacity(base.len().min(quote.len()));
        let mut others = quote.iter().peekable();
        for (date, base) in base {
            while others.next_if(|(other, _)| *other < date).is_some() {}
            if let Some((_, quote)) = others.next_if(|(other, _)| *other == date) {
                rates.push((date, quote / base));
            }
        }
        rates
    }
}

/// Whether two rows tell the same values.
fn same(a: &[Option<f64>], b: &[Option<f64>]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| match (a, b) {
            (Some(a), Some(b)) => a.to_bits() == b.to_bits(),
            (None, None) => true,
            _ => false,
        })
}

/// A currency's code: three capital letters.
fn is_currency(name: &str) -> bool {
    name.len() == 3 && name.bytes().all(|b| b.is_ascii_uppercase())
}

/// A cell of a rate: a positive finite number, or none told (empty, `N/A`).
fn value_of(cell: &str) -> Option<Option<f64>> {
    if cell.is_empty() || cell.eq_ignore_ascii_case("n/a") {
        return Some(None);
    }
    cell.parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(Some)
}

/// A date as `YYYY-MM-DD`, or as the ECB's daily file writes it (`5 December 2026`).
fn date_of(cell: &str) -> Option<Date> {
    if let Some(date) = Date::parse(cell) {
        return Some(date);
    }
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let mut parts = cell.split_whitespace();
    let (day, month, year) = (parts.next()?, parts.next()?, parts.next()?);
    let month = MONTHS
        .iter()
        .position(|name| name.eq_ignore_ascii_case(month))?
        + 1;
    let (day, year): (u32, u32) = (day.parse().ok()?, year.parse().ok()?);
    Date::parse(&format!("{year:04}-{month:02}-{day:02}"))
}

/// The beginning of a line, for a message.
fn cut(line: &str) -> String {
    line.chars().take(80).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    const ECB: &str = "Date,USD,JPY,BGN,\n2024-01-04,2,300,N/A,\n2024-01-03,2.5,250,1.9558,\n";

    /// The ECB's file (newest first, a comma at each line's end, `N/A`) is read by date, a
    /// pair is the ratio of two of its columns, and the history is known from the day after
    /// each date.
    #[test]
    fn the_ecbs_file_is_imported_and_read_as_pairs() {
        let mut reference = FxReference::default();
        let imported = reference.import(ECB, Known::NextDay).unwrap();
        assert_eq!(
            (imported.added, imported.changed, imported.already),
            (2, 0, 0)
        );
        assert_eq!(reference.currencies(), ["USD", "JPY", "BGN"]);
        assert_eq!(reference.through(), Some(day("2024-01-04")));
        let late = day("2099-01-01");
        assert_eq!(
            reference.pair("USD", "JPY", late),
            [(day("2024-01-03"), 100.0), (day("2024-01-04"), 150.0)]
        );
        assert_eq!(
            reference.pair("EUR", "USD", late),
            [(day("2024-01-03"), 2.5), (day("2024-01-04"), 2.0)]
        );
        // A currency not told on a date leaves the date out; one the file has no column of
        // gives nothing.
        assert_eq!(
            reference.per_eur("BGN", late),
            [(day("2024-01-03"), 1.9558)]
        );
        assert!(reference.pair("USD", "CHF", late).is_empty());
        // The date's own day is too early for its row.
        assert_eq!(reference.pair("USD", "JPY", day("2024-01-04")).len(), 1);
        assert!(reference.pair("USD", "JPY", day("2024-01-03")).is_empty());

        // The file's own text gives the same rates back, and the same import adds nothing.
        let again = FxReference::parse(&reference.text()).unwrap();
        assert_eq!(again, reference);
        let imported = reference.import(ECB, Known::NextDay).unwrap();
        assert_eq!(
            (imported.added, imported.changed, imported.already),
            (0, 0, 2)
        );
        assert_eq!(again, reference);
    }

    /// A value told differently later is a further row: a reader before its day known
    /// still reads the value told first, and the columns a later file lacks keep theirs.
    #[test]
    fn a_later_value_is_added_and_the_earlier_reading_stays() {
        let mut reference = FxReference::default();
        reference.import(ECB, Known::NextDay).unwrap();
        let daily = "Date, USD, CHF, \n4 January 2024, 2.2, 1.1, \n5 January 2024, 2.4, 1.2, \n";
        let imported = reference
            .import(daily, Known::From(day("2024-01-10")))
            .unwrap();
        assert_eq!(
            (imported.added, imported.changed, imported.already),
            (1, 1, 0)
        );
        assert_eq!(reference.currencies(), ["USD", "JPY", "BGN", "CHF"]);
        let rate = |at: &str| {
            reference
                .pair("USD", "JPY", day(at))
                .into_iter()
                .find(|(date, _)| *date == day("2024-01-04"))
                .map(|(_, rate)| rate)
        };
        assert_eq!(rate("2024-01-09"), Some(150.0));
        assert_eq!(rate("2024-01-10"), Some(300.0 / 2.2));
        // The new date has no yen (the later file has no such column).
        assert_eq!(reference.per_eur("USD", day("2024-01-10")).len(), 3);
        assert_eq!(reference.per_eur("JPY", day("2024-01-10")).len(), 2);
        assert_eq!(reference.per_eur("CHF", day("2024-01-09")), []);
        assert_eq!(FxReference::parse(&reference.text()).unwrap(), reference);
    }

    /// A day a text carries for a row does not make the row known before the import says a
    /// row of that date may be; a later day of the text's own is kept.
    #[test]
    fn a_day_the_text_carries_is_kept_only_where_it_is_later_than_the_imports() {
        let known = |text: &str, known: Known| {
            let mut reference = FxReference::default();
            reference.import(text, known).unwrap();
            reference.rows()[0].known
        };
        let early = "date,known,USD\n2024-01-10,2024-01-01,2\n";
        assert_eq!(known(early, Known::NextDay), day("2024-01-11"));
        assert_eq!(
            known(early, Known::From(day("2024-02-02"))),
            day("2024-02-02")
        );
        let late = "date,known,USD\n2024-01-10,2024-03-01,2\n";
        assert_eq!(
            known(late, Known::From(day("2024-02-02"))),
            day("2024-03-01")
        );
    }

    #[test]
    fn a_text_that_is_not_the_rates_is_refused() {
        let reference = FxReference::default();
        for bad in [
            "REF_AREA,TIME_PERIOD,OBS_VALUE\nUS,2024-01-04,5\n",
            "Date,USD,\n2024-01-04,-1,\n",
            "Date,USD,\n2024-01-04,abc,\n",
            "Date,USD,\n2024-13-04,1,\n",
            "Date,Dollar,\n2024-01-04,1,\n",
            "Date,USD,\n2024-01-04,1,\n2024-01-04,2,\n",
            "Date,\n2024-01-04,\n",
        ] {
            assert!(
                reference.clone().import(bad, Known::NextDay).is_err(),
                "{bad}"
            );
        }
        assert!(FxReference::parse("date,currency,per_eur,known\n").is_err());
        assert!(FxReference::parse("date,known,USD\n2024-01-04,2024-01-05\n").is_err());
        assert_eq!(FxReference::parse("").ok(), None);
    }
}
