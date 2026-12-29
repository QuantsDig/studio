//! The central banks' policy rates of the currencies of [`crate::FX_PAIRS`], kept beside the
//! Data Plane as one text file (`<data_root>/series/policy_rate.csv`, docs/spec/data.md
//! §4.16): it is no relation, so the Data Plane's format does not know it, and removing the
//! file removes the rates.
//!
//! A row says that from `date` on the rate of `currency` was `percent` (per year; empty: the
//! bank had no policy rate), and `known`, the first day (UTC) a reader may use the row. A
//! reader at a day reads, of the rows known by then, the one of the latest date: a rate
//! holds until a later row. Rows are only added, so a reading of a past day does not change
//! when later rows come.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::Date;

/// The currencies of [`crate::FX_PAIRS`], each with the area BIS files its central bank's
/// rate under (`REF_AREA` of `WS_CBPOL`).
pub const RATE_CURRENCIES: [(&str, &str); 8] = [
    ("USD", "US"),
    ("JPY", "JP"),
    ("EUR", "XM"),
    ("GBP", "GB"),
    ("AUD", "AU"),
    ("NZD", "NZ"),
    ("CAD", "CA"),
    ("CHF", "CH"),
];

/// The longest hole between two observations of a daily series of BIS that is read as days
/// without a publication (weekends, holidays); a longer one is a time without a policy rate.
const BIS_LONGEST_HOLE_DAYS: i32 = 14;

const HEADER: &str = "date,currency,percent,known";

/// The two currencies of a pair of [`crate::FX_PAIRS`] (`USD_JPY`: USD and JPY).
pub fn fx_pair_currencies(pair: &str) -> Option<(&'static str, &'static str)> {
    let (base, quote) = pair.split_once('_')?;
    let of = |name: &str| {
        RATE_CURRENCIES
            .iter()
            .find_map(|(currency, _)| (*currency == name).then_some(*currency))
    };
    Some((of(base)?, of(quote)?))
}

/// A row an import was given: its date, its rate and the day known it carries, if any.
type Given = (Date, Option<f64>, Option<Date>);

/// One row of the file.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RateRow {
    /// The first day the rate held.
    pub date: Date,
    /// Percent per year; `None`: no policy rate from `date` on.
    pub percent: Option<f64>,
    /// The first day (UTC) the row may be read.
    pub known: Date,
}

/// What an import read as the day its rows become known.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Known {
    /// The day after each row's own date: for the history, whose days of publication are
    /// not kept (a central bank announces a change by the day it takes effect).
    NextDay,
    /// One day for every new row (the day after the import).
    From(Date),
}

impl Known {
    /// The day a new row of `date` is read from. A day the text carries for the row (`own`)
    /// is kept only where it is later: a text cannot make a row known before the import
    /// says a row of that date may be.
    pub fn of(self, date: Date, own: Option<Date>) -> Date {
        let least = match self {
            Known::NextDay => date.next(),
            Known::From(day) => day.max(date.next()),
        };
        own.map_or(least, |own| own.max(least))
    }
}

/// What an import did.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Imported {
    /// The rows added, per currency.
    pub added: BTreeMap<&'static str, usize>,
    /// The rows given that the file already told (the same rate from the same date).
    pub already: usize,
}

/// The policy rates of a data root.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct PolicyRates {
    rows: BTreeMap<&'static str, Vec<RateRow>>,
    /// Per currency, the rate read from each day on, by the day: `rows` as their readers
    /// meet them.
    read: BTreeMap<&'static str, Vec<(i32, Option<f64>)>>,
}

impl PolicyRates {
    /// The file of `data_root`.
    pub fn path(data_root: &Path) -> PathBuf {
        data_root.join("series").join("policy_rate.csv")
    }

    /// The rates of `data_root`; none when the file is not there.
    pub fn open(data_root: &Path) -> io::Result<PolicyRates> {
        match crate::fsys::read_replaced_to_string(&PolicyRates::path(data_root)) {
            Ok(text) => PolicyRates::parse(&text)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(PolicyRates::default()),
            Err(error) => Err(error),
        }
    }

    /// The file's text as rates.
    pub fn parse(text: &str) -> Result<PolicyRates, String> {
        let mut rates = PolicyRates::default();
        for (number, line) in text.lines().enumerate().skip(1) {
            if line.trim().is_empty() {
                continue;
            }
            let bad = || {
                format!(
                    "policy_rate.csv の {} 行目が読めません（{line}）",
                    number + 1
                )
            };
            let cells: Vec<&str> = line.split(',').map(str::trim).collect();
            let [date, currency, percent, known] = cells[..] else {
                return Err(bad());
            };
            let currency = currency_of(currency).ok_or_else(bad)?;
            let row = RateRow {
                date: Date::parse(date).ok_or_else(bad)?,
                percent: percent_of(percent).ok_or_else(bad)?,
                known: Date::parse(known).ok_or_else(bad)?,
            };
            rates.rows.entry(currency).or_default().push(row);
        }
        rates.index();
        Ok(rates)
    }

    /// The file's text.
    pub fn text(&self) -> String {
        let mut text = format!("{HEADER}\n");
        for (currency, rows) in &self.rows {
            for row in rows {
                let percent = row.percent.map(|p| p.to_string()).unwrap_or_default();
                text.push_str(&format!(
                    "{},{currency},{percent},{}\n",
                    row.date, row.known
                ));
            }
        }
        text
    }

    /// Writes the file of `data_root` whole (beside it, then renamed onto it).
    pub fn write(&self, data_root: &Path) -> io::Result<()> {
        let path = PolicyRates::path(data_root);
        std::fs::create_dir_all(path.parent().expect("a file in series/"))?;
        crate::store::write_atomically(&path, self.text().as_bytes())
    }

    /// Adds the rows of `text` the rates do not tell yet (a rate that goes on is one row,
    /// and each currency's last row given is kept to say through which date it was
    /// filled), known as `known` says (a row that carries its own day keeps it where it is
    /// later, [`Known::of`]). `text` is the file's own form
    /// (`date,currency,percent[,known]`, one heading line) or BIS's CSV of `WS_CBPOL`
    /// (columns `REF_AREA`, `TIME_PERIOD`, `OBS_VALUE`; daily rows only).
    pub fn import(&mut self, text: &str, known: Known) -> Result<Imported, String> {
        let mut given: BTreeMap<&'static str, Vec<Given>> = BTreeMap::new();
        let mut lines = text.lines();
        let heading: Vec<String> = lines
            .next()
            .map(|line| split_csv(line.trim_start_matches('\u{feff}')))
            .unwrap_or_default();
        let column = |name: &str| heading.iter().position(|h| h.eq_ignore_ascii_case(name));
        let bis = column("REF_AREA")
            .zip(column("TIME_PERIOD"))
            .zip(column("OBS_VALUE"));
        let own = column("date")
            .zip(column("currency"))
            .zip(column("percent"));
        for (number, line) in lines.enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let bad = || format!("{} 行目が読めません（{}）", number + 2, cut(line));
            let cells = split_csv(line);
            let cell = |at: usize| cells.get(at).map(|c| c.trim()).ok_or_else(bad);
            if let Some(((area, period), value)) = bis {
                // The other frequencies (monthly) and the other areas are not read.
                if column("FREQ").is_some_and(|at| cells.get(at).is_some_and(|f| f.trim() != "D")) {
                    continue;
                }
                let area = cell(area)?;
                let Some((currency, _)) = RATE_CURRENCIES.iter().find(|(_, a)| *a == area) else {
                    continue;
                };
                let date = Date::parse(cell(period)?).ok_or_else(bad)?;
                // A day without an observation (a weekend or a holiday: `NaN`, status `M`)
                // is no row; a long run of them is a hole ([`with_holes`]).
                let Some(percent) = percent_of(cell(value)?).ok_or_else(bad)? else {
                    continue;
                };
                given
                    .entry(currency)
                    .or_default()
                    .push((date, Some(percent), None));
            } else if let Some(((date, currency), percent)) = own {
                let currency = currency_of(cell(currency)?).ok_or_else(bad)?;
                let date = Date::parse(cell(date)?).ok_or_else(bad)?;
                let percent = percent_of(cell(percent)?).ok_or_else(bad)?;
                let own_known = match column("known").and_then(|at| cells.get(at)) {
                    Some(day) if !day.trim().is_empty() => {
                        Some(Date::parse(day.trim()).ok_or_else(bad)?)
                    }
                    _ => None,
                };
                given
                    .entry(currency)
                    .or_default()
                    .push((date, percent, own_known));
            } else {
                return Err(
                    "見出しの行に date・currency・percent（または BIS の REF_AREA・TIME_PERIOD・OBS_VALUE）が要ります"
                        .into(),
                );
            }
        }
        let mut imported = Imported::default();
        for (currency, mut rows) in given {
            rows.sort_by_key(|(date, ..)| *date);
            if bis.is_some() {
                rows = with_holes(rows);
            }
            let kept = self.rows.entry(currency).or_default();
            let last = rows.len().saturating_sub(1);
            for (at, (date, percent, own_known)) in rows.into_iter().enumerate() {
                let known = known.of(date, own_known);
                // What the rows kept so far say of `date` to a reader at `day`.
                let told_at = |day: Date| {
                    kept.iter()
                        .filter(|row| row.date <= date && row.known <= day)
                        .max_by_key(|row| (row.date, row.known))
                        .map(|row| row.percent)
                };
                // The row tells nothing new only when every reader from its day on already
                // reads its rate: the reader at that day, and the reader after each row of
                // the date or of one before it that is known later (a later correction of an
                // earlier date says the same rate now, but was not read yet at this row's
                // day).
                let later = kept
                    .iter()
                    .filter(|row| row.date <= date && row.known > known)
                    .map(|row| row.known);
                let already = std::iter::once(known)
                    .chain(later)
                    .all(|day| told_at(day).is_some_and(|told| same(told, percent)));
                // The last row given is kept though it tells the same rate, so that the file
                // says through which date it was filled (once: not when it has that date).
                let fills = at == last && !kept.iter().any(|row| row.date == date);
                if already && !fills {
                    imported.already += 1;
                    continue;
                }
                kept.push(RateRow {
                    date,
                    percent,
                    known,
                });
                *imported.added.entry(currency).or_default() += 1;
            }
        }
        self.rows.retain(|_, rows| !rows.is_empty());
        self.index();
        Ok(imported)
    }

    /// The rate of `currency` a reader at `day` (UTC) reads: of the rows known by `day`, the
    /// one of the latest date. `None`: no row is known yet, or there was no policy rate.
    pub fn at(&self, currency: &str, day: Date) -> Option<f64> {
        let read = self.read.get(currency)?;
        let after = read.partition_point(|(from, _)| *from <= day.0);
        read[..after].last().and_then(|(_, percent)| *percent)
    }

    /// Per currency that has rows, the latest date a row tells of.
    pub fn through(&self) -> Vec<(&'static str, Date)> {
        self.rows
            .iter()
            .filter_map(|(currency, rows)| {
                rows.iter()
                    .map(|row| row.date)
                    .max()
                    .map(|date| (*currency, date))
            })
            .collect()
    }

    /// The rates of `rows`, each with its currency (one of [`RATE_CURRENCIES`]).
    pub(crate) fn from_rows(rows: impl IntoIterator<Item = (&'static str, RateRow)>) -> Self {
        let mut rates = PolicyRates::default();
        for (currency, row) in rows {
            rates.rows.entry(currency).or_default().push(row);
        }
        rates.index();
        rates
    }

    /// Every row with its currency.
    pub(crate) fn each(&self) -> impl Iterator<Item = (&'static str, RateRow)> + '_ {
        self.rows
            .iter()
            .flat_map(|(currency, rows)| rows.iter().map(|row| (*currency, *row)))
    }

    /// The rows of `currency`, by date and then by the day known.
    pub fn rows(&self, currency: &str) -> &[RateRow] {
        self.rows.get(currency).map_or(&[], Vec::as_slice)
    }

    fn index(&mut self) {
        self.read.clear();
        for (currency, rows) in &mut self.rows {
            rows.sort_by_key(|row| (row.date, row.known));
            let mut by_known: Vec<&RateRow> = rows.iter().collect();
            by_known.sort_by_key(|row| (row.known, row.date));
            let mut read: Vec<(i32, Option<f64>)> = Vec::new();
            let mut latest = i32::MIN;
            for row in by_known {
                if row.date.0 < latest {
                    continue;
                }
                latest = row.date.0;
                match read.last_mut() {
                    Some((from, percent)) if *from == row.known.0 => *percent = row.percent,
                    _ => read.push((row.known.0, row.percent)),
                }
            }
            self.read.insert(currency, read);
        }
    }
}

/// Whether two rates are the same reading.
fn same(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.to_bits() == b.to_bits(),
        (None, None) => true,
        _ => false,
    }
}

/// The daily rows of BIS with a row of no rate after each observation that is followed by
/// a hole longer than [`BIS_LONGEST_HOLE_DAYS`].
fn with_holes(rows: Vec<Given>) -> Vec<Given> {
    let mut out = Vec::with_capacity(rows.len());
    for (k, row) in rows.iter().enumerate() {
        out.push(*row);
        if let Some(next) = rows.get(k + 1)
            && next.0.0 - row.0.0 > BIS_LONGEST_HOLE_DAYS
            && row.1.is_some()
        {
            out.push((row.0.next(), None, None));
        }
    }
    out
}

pub(crate) fn currency_of(name: &str) -> Option<&'static str> {
    RATE_CURRENCIES
        .iter()
        .find_map(|(currency, _)| (*currency == name).then_some(*currency))
}

/// A cell of percent: a finite number, or no rate (empty, `NaN`).
fn percent_of(cell: &str) -> Option<Option<f64>> {
    if cell.is_empty() || cell.eq_ignore_ascii_case("nan") {
        return Some(None);
    }
    cell.parse::<f64>().ok().filter(|p| p.is_finite()).map(Some)
}

/// The cells of a CSV line: a cell in double quotes may hold commas and doubled quotes.
fn split_csv(line: &str) -> Vec<String> {
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => cells.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    cells.push(cell);
    cells
}

/// The beginning of a line, for a message.
fn cut(line: &str) -> String {
    line.chars().take(80).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Date {
        Date::parse(text).expect("a date")
    }

    #[test]
    fn a_rate_is_read_from_the_day_it_is_known_and_holds_until_a_later_row() {
        let mut rates = PolicyRates::default();
        let imported = rates
            .import(
                "date,currency,percent\n2020-01-10,USD,1.5\n2020-03-04,USD,1.0\n2020-01-10,JPY,-0.1\n",
                Known::NextDay,
            )
            .expect("imports");
        assert_eq!(imported.added.get("USD"), Some(&2));
        assert_eq!(rates.at("USD", day("2020-01-10")), None);
        assert_eq!(rates.at("USD", day("2020-01-11")), Some(1.5));
        assert_eq!(rates.at("USD", day("2020-03-04")), Some(1.5));
        assert_eq!(rates.at("USD", day("2020-03-05")), Some(1.0));
        assert_eq!(rates.at("USD", day("2030-01-01")), Some(1.0));
        assert_eq!(rates.at("JPY", day("2020-02-01")), Some(-0.1));
        assert_eq!(rates.at("EUR", day("2020-02-01")), None);
        assert_eq!(fx_pair_currencies("USD_JPY"), Some(("USD", "JPY")));
        // The file's text reads back the same.
        assert_eq!(PolicyRates::parse(&rates.text()).expect("parses"), rates);
    }

    #[test]
    fn a_later_import_adds_only_what_is_new_and_never_changes_a_past_reading() {
        let mut rates = PolicyRates::default();
        rates
            .import(
                "date,currency,percent\n2026-11-01,USD,4.0\n",
                Known::NextDay,
            )
            .expect("imports");
        // Imported on 12-06: the change of 11-20 is known from 12-07, not from 11-21.
        let imported = rates
            .import(
                "date,currency,percent\n2026-11-01,USD,4.0\n2026-11-20,USD,3.75\n2026-11-25,USD,3.75\n",
                Known::From(day("2026-12-07")),
            )
            .expect("imports");
        assert_eq!((imported.added.get("USD"), imported.already), (Some(&2), 1));
        assert_eq!(rates.at("USD", day("2026-11-21")), Some(4.0));
        assert_eq!(rates.at("USD", day("2026-12-06")), Some(4.0));
        assert_eq!(rates.at("USD", day("2026-12-07")), Some(3.75));
        // A correction of an old date, known later, does not hide the newer row.
        rates
            .import(
                "date,currency,percent,known\n2026-11-10,USD,3.9,2026-12-20\n",
                Known::NextDay,
            )
            .expect("imports");
        assert_eq!(rates.at("USD", day("2026-12-25")), Some(3.75));
        assert_eq!(rates.through(), [("USD", day("2026-11-25"))]);
        // The same file again adds nothing.
        let again = rates
            .import(
                "date,currency,percent\n2026-11-20,USD,3.75\n2026-11-25,USD,3.75\n",
                Known::From(day("2026-12-30")),
            )
            .expect("imports");
        assert!(again.added.is_empty());
    }

    /// A day a text carries for a row does not make the row known before the import says a
    /// row of that date may be: the day after the import, or the day after the row's date.
    #[test]
    fn a_day_the_text_carries_is_kept_only_where_it_is_later_than_the_imports() {
        let text = "date,currency,percent,known\n2020-01-10,USD,1.5,2020-01-01\n";
        let mut history = PolicyRates::default();
        history.import(text, Known::NextDay).expect("imports");
        assert_eq!(history.at("USD", day("2020-01-10")), None);
        assert_eq!(history.at("USD", day("2020-01-11")), Some(1.5));
        let mut ordinary = PolicyRates::default();
        ordinary
            .import(text, Known::From(day("2020-02-02")))
            .expect("imports");
        assert_eq!(ordinary.at("USD", day("2020-02-01")), None);
        assert_eq!(ordinary.at("USD", day("2020-02-02")), Some(1.5));
        // A later day of the text's own is kept, and the file's own text read as a history
        // gives the same file again.
        let mut later = PolicyRates::default();
        later
            .import(
                "date,currency,percent,known\n2020-01-10,USD,1.5,2020-03-01\n",
                Known::From(day("2020-02-02")),
            )
            .expect("imports");
        assert_eq!(later.at("USD", day("2020-02-29")), None);
        assert_eq!(later.at("USD", day("2020-03-01")), Some(1.5));
        let mut again = PolicyRates::default();
        again
            .import(&later.text(), Known::NextDay)
            .expect("imports");
        assert_eq!(again, later);
    }

    /// A row that tells the rate a later correction of an earlier date also tells is kept:
    /// the correction was not read yet at the row's day. And a correction added later does
    /// not change what an earlier day read.
    #[test]
    fn a_row_a_later_correction_agrees_with_is_kept_and_no_past_reading_changes() {
        let mut rates = PolicyRates::default();
        let mut import = |text: &str| rates.import(text, Known::NextDay).expect("imports");
        import("date,currency,percent,known\n2020-01-01,USD,5,2020-01-02\n");
        import("date,currency,percent,known\n2020-01-01,USD,6,2020-03-01\n");
        let february = import("date,currency,percent,known\n2020-02-01,USD,6,2020-02-02\n");
        assert_eq!(february.added.get("USD"), Some(&1));
        let days = ["2020-01-15", "2020-02-10", "2020-02-29", "2020-03-01"].map(day);
        let read = |rates: &PolicyRates| days.map(|at| rates.at("USD", at));
        assert_eq!(read(&rates), [Some(5.0), Some(6.0), Some(6.0), Some(6.0)]);
        let before = read(&rates);
        rates
            .import(
                "date,currency,percent,known\n2020-04-01,USD,7,2020-04-02\n\
                 2020-01-20,USD,4,2020-05-01\n",
                Known::NextDay,
            )
            .expect("imports");
        assert_eq!(rates.rows("USD").len(), 5);
        assert_eq!(read(&rates), before);
        // The same rows again add nothing.
        let again = rates
            .import(
                "date,currency,percent,known\n2020-02-01,USD,6,2020-02-02\n",
                Known::NextDay,
            )
            .expect("imports");
        assert!(again.added.is_empty());
    }

    #[test]
    fn the_csv_of_bis_is_read_by_its_columns_and_a_long_hole_is_no_rate() {
        let text = "FREQ,REF_AREA,COMPILATION,TIME_PERIOD,OBS_VALUE\n\
            D,JP,\"a note, with a comma\",2013-04-01,0.1\n\
            D,JP,\"a note, with a comma\",2013-04-03,0.1\n\
            D,JP,\"a note, with a comma\",2016-09-21,-0.1\n\
            D,XM,note,2013-04-01,0.75\n\
            D,XM,note,2013-04-02,NaN\n\
            M,XM,note,2013-04,0.75\n\
            D,BR,note,2013-04-01,7.25\n";
        let mut rates = PolicyRates::default();
        rates.import(text, Known::NextDay).expect("imports");
        assert_eq!(rates.at("JPY", day("2013-04-04")), Some(0.1));
        assert_eq!(rates.at("JPY", day("2014-01-01")), None);
        assert_eq!(rates.at("JPY", day("2016-09-22")), Some(-0.1));
        assert_eq!(rates.at("EUR", day("2013-04-02")), Some(0.75));
        // A day BIS gives without a value is as a day without a row: the rate goes on.
        assert_eq!(rates.at("EUR", day("2013-04-03")), Some(0.75));
        assert_eq!(rates.rows("EUR").len(), 1);
        assert!(rates.rows("USD").is_empty());
    }

    #[test]
    fn a_line_that_cannot_be_read_stops_the_import() {
        let mut rates = PolicyRates::default();
        let error = rates
            .import(
                "date,currency,percent\n2020-01-10,XXX,1.5\n",
                Known::NextDay,
            )
            .expect_err("an unknown currency");
        assert!(error.contains("2 行目"), "{error}");
        assert!(rates.import("a,b\n1,2\n", Known::NextDay).is_err());
    }
}
