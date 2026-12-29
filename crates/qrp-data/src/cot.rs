//! The CFTC's Commitments of Traders of the currency futures, kept beside the Data Plane as
//! one text file (`<data_root>/series/cot.csv`, docs/spec/data.md §4.21): it is no relation,
//! so the Data Plane's format does not know it, and removing the file removes the reports.
//!
//! A row says what the report of `date` (a Tuesday as a rule) told of `market`: the open
//! interest and the contracts held long and short by the kinds of traders of the two
//! reports read (Legacy: noncommercial, commercial; Traders in Financial Futures: dealers,
//! asset managers, leveraged funds), futures only; an empty cell: not told. `known` is the
//! first day (UTC) a reader may use the row. A reader at a day reads, per date and market,
//! the row known by then that became known last. Rows are only added: a report told
//! differently later, or completed by the other report's columns, is a further row of the
//! same date and market, so a reading of a past day does not change.
//!
//! The day a report came out on is kept apart (`<data_root>/series/cot_released.csv`,
//! [`CotReleased`]): the reports of a data root ([`Cot::open`]) are read from the day after
//! the day their date's report came out on, and the reports of a date with no such record
//! are not read at all. The CFTC's files do not say when a report came out, and a guess (a
//! week after the date) read reports weeks before they were out in the times the CFTC had
//! stopped (the report of 2025-09-30 came out on 2025-11-19).

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::Date;

/// The markets kept, each with the CFTC's code of its contract market (the code stays while
/// the names change). `DXY` is the U.S. dollar index of ICE.
pub const COT_MARKETS: [(&str, &str); 9] = [
    ("EUR", "099741"),
    ("JPY", "097741"),
    ("GBP", "096742"),
    ("AUD", "232741"),
    ("CAD", "090741"),
    ("CHF", "092741"),
    ("NZD", "112741"),
    ("MXN", "095741"),
    ("DXY", "098662"),
];

/// The code 099741 was the European currency unit's before the euro: its rows before this
/// day are not kept.
const EUR_FROM: &str = "1999-01-01";

/// The columns of a row after `date,market,known`, each with the headings it is read from
/// in the CFTC's files ([`heading_key`] of them): the yearly text files of the Legacy
/// report (`Noncommercial Positions-Long (All)`) and of the Traders in Financial Futures
/// report (`Lev_Money_Positions_Long_All`), and the public reporting site's CSV of either
/// (`noncomm_positions_long_all`, `lev_money_positions_long`).
pub const COT_COLUMNS: [(&str, &[&str]); 11] = [
    ("open_interest", &["open_interest_all"]),
    (
        "noncomm_long",
        &[
            "noncommercial_positions_long_all",
            "noncomm_positions_long_all",
        ],
    ),
    (
        "noncomm_short",
        &[
            "noncommercial_positions_short_all",
            "noncomm_positions_short_all",
        ],
    ),
    (
        "comm_long",
        &["commercial_positions_long_all", "comm_positions_long_all"],
    ),
    (
        "comm_short",
        &["commercial_positions_short_all", "comm_positions_short_all"],
    ),
    (
        "dealer_long",
        &["dealer_positions_long_all", "dealer_positions_long"],
    ),
    (
        "dealer_short",
        &["dealer_positions_short_all", "dealer_positions_short"],
    ),
    (
        "asset_long",
        &["asset_mgr_positions_long_all", "asset_mgr_positions_long"],
    ),
    (
        "asset_short",
        &["asset_mgr_positions_short_all", "asset_mgr_positions_short"],
    ),
    (
        "lev_long",
        &["lev_money_positions_long_all", "lev_money_positions_long"],
    ),
    (
        "lev_short",
        &["lev_money_positions_short_all", "lev_money_positions_short"],
    ),
];

/// The headings of the report's date and of the market's code in the CFTC's files.
/// The headings of the report's date, the first one a file gives is read. The yearly files
/// of the Traders in Financial Futures report of 2010 to 2012 and the bundle of 2006 to 2016
/// head it `Report_Date_as_MM_DD_YYYY`.
const DATE_HEADINGS: [&str; 3] = [
    "report_date_as_yyyy_mm_dd",
    "as_of_date_in_form_yyyy_mm_dd",
    "report_date_as_mm_dd_yyyy",
];
const CODE_HEADING: &str = "cftc_contract_market_code";
/// Says whether a file holds futures only or futures and options combined, where it is.
const COMBINED_HEADING: &str = "futonly_or_combined";

/// The days after a report's date its history is read from: reports come out on the Friday
/// after their Tuesday as a rule, later around holidays, and the days they came out on in
/// the past are not kept by the source.
pub const COT_HISTORY_KNOWN_AFTER_DAYS: i32 = 7;

/// The values of a row, in the order of [`COT_COLUMNS`]; contracts.
pub type CotValues = [Option<f64>; COT_COLUMNS.len()];

/// One row of the file.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CotRow {
    /// The day the report is of.
    pub date: Date,
    /// One of [`COT_MARKETS`].
    pub market: &'static str,
    /// The first day (UTC) the row may be read.
    pub known: Date,
    pub values: CotValues,
}

/// What an import reads as the day its rows become known.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CotKnown {
    /// [`COT_HISTORY_KNOWN_AFTER_DAYS`] after each row's own date: for the history.
    History,
    /// One day for every new row (the day after the import).
    From(Date),
}

/// What an import did.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct CotImported {
    /// Rows added for a date and market the file did not tell of.
    pub added: usize,
    /// Rows added for a date and market it told of with another value of a column given.
    pub changed: usize,
    /// Rows given that the file already told.
    pub already: usize,
    /// Rows of the text of other markets (and of the code 099741 before the euro): left.
    pub other_markets: usize,
}

/// A row an import was given: per column of [`COT_COLUMNS`] given its value, and the day
/// known the row carries, if any.
type Given = (Vec<(usize, Option<f64>)>, Option<Date>);

/// The days the reports came out on, kept beside the reports
/// (`<data_root>/series/cot_released.csv`, `date,released,source`, one heading line): per
/// date of a report, the day (in the CFTC's own time, U.S. Eastern) it came out on and where
/// that is recorded (a link, or `observed` with the day an import first saw the report). One
/// row a date; rows are only added.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct CotReleased {
    days: BTreeMap<Date, (Date, String)>,
}

const RELEASED_HEADING: &str = "date,released,source";

impl CotReleased {
    /// The file of `data_root`.
    pub fn path(data_root: &Path) -> PathBuf {
        data_root.join("series").join("cot_released.csv")
    }

    /// The records of `data_root`; none when the file is not there.
    pub fn open(data_root: &Path) -> io::Result<CotReleased> {
        match crate::fsys::read_replaced_to_string(&CotReleased::path(data_root)) {
            Ok(text) => {
                let mut released = CotReleased::default();
                released
                    .add(&text)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                Ok(released)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(CotReleased::default()),
            Err(error) => Err(error),
        }
    }

    /// Adds the records of `text` (the file's form) of the dates not recorded yet and says
    /// how many were added and how many were there already with the same day. A date
    /// recorded with another day is refused, as is a day that came out before its date or a
    /// row without a source: nothing is added then.
    pub fn add(&mut self, text: &str) -> Result<(usize, usize), String> {
        let mut lines = text.lines();
        let heading = lines.next().map(|line| line.trim_start_matches('\u{feff}'));
        if heading.map(str::trim) != Some(RELEASED_HEADING) {
            return Err(format!(
                "cot_released.csv の見出しが {RELEASED_HEADING} ではありません"
            ));
        }
        let mut given: BTreeMap<Date, (Date, String)> = BTreeMap::new();
        let mut already = 0;
        for (number, line) in lines.enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let bad = |why: &str| {
                format!(
                    "cot_released.csv の {} 行目が読めません（{why}: {}）",
                    number + 2,
                    cut(line)
                )
            };
            let mut cells = line.splitn(3, ',').map(str::trim);
            let date = cells.next().and_then(Date::parse);
            let released = cells.next().and_then(Date::parse);
            let source = cells.next().unwrap_or_default();
            let (Some(date), Some(released)) = (date, released) else {
                return Err(bad("日付"));
            };
            if released < date {
                return Err(bad("公表日が基準日より前"));
            }
            if source.is_empty() {
                return Err(bad("source が空"));
            }
            let kept = self.days.get(&date).or_else(|| given.get(&date));
            match kept {
                Some((day, _)) if *day == released => already += 1,
                Some((day, _)) => {
                    return Err(format!(
                        "{date} の公表日は {day} と記録済みです（{released} とは書き換えません。直すときは cot_released.csv のその行を人が直します）"
                    ));
                }
                None => {
                    given.insert(date, (released, source.to_owned()));
                }
            }
        }
        let added = given.len();
        self.days.extend(given);
        Ok((added, already))
    }

    /// Records that the report of `date` was first seen by an import on `seen` (UTC), for
    /// a date with no record. Says whether it was added.
    pub fn observe(&mut self, date: Date, seen: Date) -> bool {
        if self.days.contains_key(&date) {
            return false;
        }
        self.days
            .insert(date, (seen.max(date), format!("observed {seen}")));
        true
    }

    /// The day the report of `date` came out on, when it is recorded.
    pub fn of(&self, date: Date) -> Option<Date> {
        self.days.get(&date).map(|(day, _)| *day)
    }

    /// The record of `days`: per date of a report, the day it came out on and where that is
    /// recorded.
    pub(crate) fn from_days(days: BTreeMap<Date, (Date, String)>) -> CotReleased {
        CotReleased { days }
    }

    /// Per date of a report, the day it came out on and where that is recorded.
    pub(crate) fn days(&self) -> &BTreeMap<Date, (Date, String)> {
        &self.days
    }

    /// How many dates are recorded.
    pub fn len(&self) -> usize {
        self.days.len()
    }

    /// Whether no date is recorded.
    pub fn is_empty(&self) -> bool {
        self.days.is_empty()
    }

    /// The file's text.
    pub fn text(&self) -> String {
        let mut text = format!("{RELEASED_HEADING}\n");
        for (date, (released, source)) in &self.days {
            text.push_str(&format!("{date},{released},{source}\n"));
        }
        text
    }

    /// Writes the file of `data_root` whole (beside it, then renamed onto it).
    pub fn write(&self, data_root: &Path) -> io::Result<()> {
        let path = CotReleased::path(data_root);
        std::fs::create_dir_all(path.parent().expect("a file in series/"))?;
        crate::store::write_atomically(&path, self.text().as_bytes())
    }
}

/// The reports of a data root.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Cot {
    /// By date, market and then by the day known.
    rows: Vec<CotRow>,
    /// The days the reports came out on, when the reports are read by them ([`Cot::open`],
    /// [`Cot::released_by`]); `None`: every row is read by its own `known` (an import in
    /// memory, the tests).
    released: Option<CotReleased>,
    /// What a reader reads: `rows` when `released` is `None`. Else the rows of the dates
    /// recorded, the first row of a date and market known from the day after its report
    /// came out and a later row of it from its own `known` (not before that day).
    usable: Vec<CotRow>,
    /// Per market of [`COT_MARKETS`], by day: from that day (UTC) on, the row of `rows` a
    /// reader of the latest report reads ([`Cot::at`]).
    read: Vec<Vec<(i32, usize)>>,
    /// The same of the report before that one ([`Cot::before`]).
    read_before: Vec<Vec<(i32, usize)>>,
}

impl Cot {
    /// The file of `data_root`.
    pub fn path(data_root: &Path) -> PathBuf {
        data_root.join("series").join("cot.csv")
    }

    /// The reports of `data_root`, read by the days they came out on
    /// ([`CotReleased::open`]: a report of a date with no record is not read); none when
    /// the file is not there.
    pub fn open(data_root: &Path) -> io::Result<Cot> {
        let cot = match crate::fsys::read_replaced_to_string(&Cot::path(data_root)) {
            Ok(text) => Cot::parse(&text)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Cot::default(),
            Err(error) => return Err(error),
        };
        Ok(cot.released_by(CotReleased::open(data_root)?))
    }

    /// The reports of `rows`, each read by its own `known`.
    pub(crate) fn from_rows(rows: Vec<CotRow>) -> Cot {
        let mut cot = Cot {
            rows,
            ..Cot::default()
        };
        cot.sort();
        cot
    }

    /// The same reports read by the days they came out on.
    pub fn released_by(mut self, released: CotReleased) -> Cot {
        self.released = Some(released);
        self.sort();
        self
    }

    /// The dates of the rows that are not read because no day their report came out on is
    /// recorded. None when the reports are not read by those days.
    pub fn unreleased(&self) -> Vec<Date> {
        let Some(released) = &self.released else {
            return Vec::new();
        };
        let mut dates: Vec<Date> = self
            .rows
            .iter()
            .map(|row| row.date)
            .filter(|date| released.of(*date).is_none())
            .collect();
        dates.dedup();
        dates
    }

    /// The file's text as reports (`date,market,known,<columns>`, one heading line).
    pub fn parse(text: &str) -> Result<Cot, String> {
        let mut lines = text.lines();
        if lines.next().map(str::trim) != Some(heading().as_str()) {
            return Err(format!("cot.csv の見出しが {} ではありません", heading()));
        }
        let mut cot = Cot::default();
        for (number, line) in lines.enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let bad = || {
                format!(
                    "cot.csv の {} 行目が読めません（{}）",
                    number + 2,
                    cut(line)
                )
            };
            let cells: Vec<&str> = line.split(',').map(str::trim).collect();
            if cells.len() != COT_COLUMNS.len() + 3 {
                return Err(bad());
            }
            let mut values = [None; COT_COLUMNS.len()];
            for (value, cell) in values.iter_mut().zip(&cells[3..]) {
                *value = value_of(cell).ok_or_else(bad)?;
            }
            cot.rows.push(CotRow {
                date: Date::parse(cells[0]).ok_or_else(bad)?,
                market: market_named(cells[1]).ok_or_else(bad)?,
                known: Date::parse(cells[2]).ok_or_else(bad)?,
                values,
            });
        }
        cot.sort();
        Ok(cot)
    }

    fn sort(&mut self) {
        self.rows
            .sort_by_key(|row| (row.date, market_order(row.market), row.known));
        self.usable = match &self.released {
            None => self.rows.clone(),
            Some(released) => {
                let mut usable: Vec<CotRow> = Vec::new();
                // The date, market and own `known` of the first row of the report at hand.
                let mut first: Option<(Date, &str, Date)> = None;
                for row in &self.rows {
                    let Some(out) = released.of(row.date) else {
                        continue;
                    };
                    let from = out.next();
                    let told = match first {
                        Some((date, market, told)) if (date, market) == (row.date, row.market) => {
                            told
                        }
                        _ => {
                            first = Some((row.date, row.market, row.known));
                            row.known
                        }
                    };
                    // A row told no later than the first (the other report's file of the
                    // same import, or of the same history) came out with it; only a row
                    // told later keeps its own day.
                    let known = if row.known <= told {
                        from
                    } else {
                        row.known.max(from)
                    };
                    usable.push(CotRow { known, ..*row });
                }
                usable
            }
        };
        self.read = vec![Vec::new(); COT_MARKETS.len()];
        self.read_before = vec![Vec::new(); COT_MARKETS.len()];
        let mut by_known: Vec<usize> = (0..self.usable.len()).collect();
        by_known.sort_by_key(|&at| (self.usable[at].known, self.usable[at].date));
        let told = |read: &mut Vec<(i32, usize)>, known: Date, at: usize| match read.last_mut() {
            Some((day, last)) if *day == known.0 => *last = at,
            _ => read.push((known.0, at)),
        };
        for at in by_known {
            let row = &self.usable[at];
            let market = market_order(row.market);
            let latest = self.read[market].last().map(|(_, last)| *last);
            let before = self.read_before[market].last().map(|(_, last)| *last);
            match latest {
                // A report of an earlier date told later is not the latest report: it is
                // the one before it when no report between the two is known.
                Some(latest) if self.usable[latest].date > row.date => {
                    if before.is_none_or(|before| self.usable[before].date <= row.date) {
                        told(&mut self.read_before[market], row.known, at);
                    }
                }
                Some(latest) if self.usable[latest].date < row.date => {
                    told(&mut self.read_before[market], row.known, latest);
                    told(&mut self.read[market], row.known, at);
                }
                _ => told(&mut self.read[market], row.known, at),
            }
        }
    }

    /// The latest report of `market` a reader at `day` (UTC) reads: of the rows known by
    /// `day`, the one of the latest date, as it was told last by then. `None`: no row of the
    /// market is known yet.
    pub fn at(&self, market: &str, day: Date) -> Option<&CotRow> {
        self.read_at(&self.read, market, day)
    }

    /// The report before the latest one ([`Cot::at`]) a reader at `day` (UTC) reads: of the
    /// rows known by `day`, the one of the latest date before that report's, as it was told
    /// last by then. `None`: fewer than two reports of the market are known yet.
    pub fn before(&self, market: &str, day: Date) -> Option<&CotRow> {
        self.read_at(&self.read_before, market, day)
    }

    fn read_at(&self, read: &[Vec<(i32, usize)>], market: &str, day: Date) -> Option<&CotRow> {
        let read = read.get(COT_MARKETS.iter().position(|(name, _)| *name == market)?)?;
        let after = read.partition_point(|(known, _)| *known <= day.0);
        read[..after].last().map(|(_, at)| &self.usable[*at])
    }

    /// Per market that has rows a reader reads, the first and the latest date such a row
    /// tells of.
    pub fn span(&self) -> Vec<(&'static str, Date, Date)> {
        COT_MARKETS
            .iter()
            .filter_map(|(market, _)| {
                let mut dates = self
                    .usable
                    .iter()
                    .filter(|row| row.market == *market)
                    .map(|row| row.date);
                let first = dates.next()?;
                Some((*market, first, dates.next_back().unwrap_or(first)))
            })
            .collect()
    }

    /// The market a currency's reports are kept under: its own futures', and for the U.S.
    /// dollar the dollar index's (`DXY`). `None`: no market of the currency is kept.
    pub fn market_of(currency: &str) -> Option<&'static str> {
        market_named(if currency == "USD" { "DXY" } else { currency })
    }

    /// The file's text.
    pub fn text(&self) -> String {
        let mut text = heading();
        text.push('\n');
        for row in &self.rows {
            text.push_str(&format!("{},{},{}", row.date, row.market, row.known));
            for value in &row.values {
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
        let path = Cot::path(data_root);
        std::fs::create_dir_all(path.parent().expect("a file in series/"))?;
        crate::store::write_atomically(&path, self.text().as_bytes())
    }

    /// Adds the rows of `text` the reports do not tell yet, known as `known` says. `text`
    /// is one of the CFTC's files of futures only (a yearly text file of the Legacy report
    /// or of the Traders in Financial Futures report, or the public reporting site's CSV of
    /// either; the columns are found by their headings, the markets by their codes, and the
    /// rows of other markets are left) or the file's own form. A date and market is
    /// compared by the columns the text gives: a column it does not give keeps what the
    /// file told, so the two reports of one date fill one row.
    pub fn import(&mut self, text: &str, known: CotKnown) -> Result<CotImported, String> {
        let mut lines = text.lines();
        let headings: Vec<String> = lines
            .next()
            .map(|line| line.trim_start_matches('\u{feff}'))
            .and_then(cells_of)
            .unwrap_or_default()
            .iter()
            .map(|cell| heading_key(cell))
            .collect();
        let column = |names: &[&str]| headings.iter().position(|h| names.contains(&h.as_str()));
        let own = headings.first().is_some_and(|h| h == "date")
            && headings.get(1).is_some_and(|h| h == "market");
        let (date_at, market_at, known_at) = if own {
            (0, 1, column(&["known"]))
        } else {
            let date_at = DATE_HEADINGS.iter().find_map(|name| column(&[*name]));
            let (Some(date_at), Some(code_at)) = (date_at, column(&[CODE_HEADING])) else {
                return Err(
                    "見出しの行に報告の日と CFTC_Contract_Market_Code がありません（CFTC の先物だけの Legacy か Traders in Financial Futures のファイルを渡します）"
                        .into(),
                );
            };
            (date_at, code_at, None)
        };
        let columns: Vec<(usize, usize)> = COT_COLUMNS
            .iter()
            .enumerate()
            .filter_map(|(position, (name, names))| {
                let at = if own { column(&[*name]) } else { column(names) };
                at.map(|at| (at, position))
            })
            .collect();
        if columns.is_empty() {
            return Err("見出しの行に建玉の列がありません".into());
        }
        let combined_at = column(&[COMBINED_HEADING]);
        let euro_from = Date::parse(EUR_FROM).expect("a day");
        let mut imported = CotImported::default();
        let mut given: BTreeMap<(Date, usize), Given> = BTreeMap::new();
        for (number, line) in lines.enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let bad = || format!("{} 行目が読めません（{}）", number + 2, cut(line));
            let cells = cells_of(line).ok_or_else(bad)?;
            let cell = |at: usize| cells.get(at).map_or("", |cell| cell.trim());
            let market = if own {
                Some(market_named(cell(market_at)).ok_or_else(bad)?)
            } else {
                COT_MARKETS
                    .iter()
                    .find_map(|(market, code)| (*code == cell(market_at)).then_some(*market))
            };
            let Some(market) = market else {
                imported.other_markets += 1;
                continue;
            };
            let date = report_date(cell(date_at)).ok_or_else(bad)?;
            if market == "EUR" && date < euro_from {
                imported.other_markets += 1;
                continue;
            }
            if combined_at.is_some_and(|at| !cell(at).eq_ignore_ascii_case("FutOnly")) {
                return Err(format!(
                    "{} 行目は先物だけの報告ではありません（先物とオプションを合わせたファイルは読みません）",
                    number + 2
                ));
            }
            let mut values = Vec::with_capacity(columns.len());
            for (at, position) in &columns {
                values.push((*position, value_of(cell(*at)).ok_or_else(bad)?));
            }
            let told = match known_at.map(cell) {
                Some(day) if !day.is_empty() => Some(Date::parse(day).ok_or_else(bad)?),
                _ => None,
            };
            // The file's own form tells a report again in a later line: the last one is read.
            if given
                .insert((date, market_order(market)), (values, told))
                .is_some()
                && !own
            {
                return Err(format!("{date} の {market} の行が2つあります"));
            }
        }
        for ((date, order), (given, told)) in given {
            let market = COT_MARKETS[order].0;
            // What the rows kept so far say of the date and market, read with every row known.
            let before = self
                .rows
                .iter()
                .rfind(|row| row.date == date && row.market == market);
            let mut values = before.map_or([None; COT_COLUMNS.len()], |row| row.values);
            for (position, value) in given {
                values[position] = value;
            }
            match before {
                Some(row) if same(&row.values, &values) => {
                    imported.already += 1;
                    continue;
                }
                Some(_) => imported.changed += 1,
                None => imported.added += 1,
            }
            // A day the text carries for the row is kept only where it is later: a text
            // cannot make a row known before the import says a row of that date may be.
            let least = match known {
                CotKnown::History => Date(date.0 + COT_HISTORY_KNOWN_AFTER_DAYS),
                CotKnown::From(day) => day.max(date.next()),
            };
            let known = told.map_or(least, |own| own.max(least));
            // A row of a date and market already told is read after the ones before it.
            let known = before.map_or(known, |row| known.max(row.known));
            self.rows.push(CotRow {
                date,
                market,
                known,
                values,
            });
        }
        self.sort();
        Ok(imported)
    }

    /// The rows, by date, market and then by the day known.
    pub fn rows(&self) -> &[CotRow] {
        &self.rows
    }

    /// The latest date a row tells of.
    pub fn through(&self) -> Option<Date> {
        self.rows.last().map(|row| row.date)
    }

    /// The reports of `market` as a reader at `day` (UTC) reads them: per date, the row
    /// known by `day` that became known last. By date.
    pub fn reports(&self, market: &str, day: Date) -> Vec<CotRow> {
        let mut reports: Vec<CotRow> = Vec::new();
        for row in self
            .usable
            .iter()
            .filter(|row| row.market == market && row.known <= day)
        {
            match reports.last_mut() {
                Some(last) if last.date == row.date => *last = *row,
                _ => reports.push(*row),
            }
        }
        reports
    }
}

/// The heading line of the file.
fn heading() -> String {
    let mut heading = String::from("date,market,known");
    for (name, _) in COT_COLUMNS {
        heading.push(',');
        heading.push_str(name);
    }
    heading
}

/// The date of a report's cell: `2024-01-09`, or the month, day and year of the older
/// files (`12/27/2016`, `1/5/2010`), either with a time of day after it (the public
/// reporting site's `2024-01-09T00:00:00.000`, the bundle's `12/27/2016 12:00:00 AM`).
fn report_date(cell: &str) -> Option<Date> {
    let day = cell
        .split(|c: char| c == 'T' || c.is_whitespace())
        .next()
        .unwrap_or("");
    if !day.contains('/') {
        return Date::parse(day);
    }
    let mut parts = day.split('/');
    let (month, of_month, year) = (parts.next()?, parts.next()?, parts.next()?);
    let digits = |text: &str, least: usize, most: usize| {
        (least..=most).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
    };
    if parts.next().is_some()
        || !digits(month, 1, 2)
        || !digits(of_month, 1, 2)
        || !digits(year, 4, 4)
    {
        return None;
    }
    Date::from_ymd(
        year.parse().ok()?,
        month.parse().ok()?,
        of_month.parse().ok()?,
    )
}

/// A heading as it is compared: lower case, each run of other characters than letters and
/// digits one `_`, none at the ends (`Noncommercial Positions-Long (All)` and
/// `noncommercial_positions_long_all` are one heading).
fn heading_key(heading: &str) -> String {
    let mut key = String::with_capacity(heading.len());
    for c in heading.trim().chars() {
        if c.is_ascii_alphanumeric() {
            key.push(c.to_ascii_lowercase());
        } else if !key.is_empty() && !key.ends_with('_') {
            key.push('_');
        }
    }
    if key.ends_with('_') {
        key.pop();
    }
    key
}

/// The cells of a CSV line: a cell may stand in double quotes (with a comma in it, and `""`
/// for a quote). `None`: a quote is not closed.
fn cells_of(line: &str) -> Option<Vec<String>> {
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => cells.push(std::mem::take(&mut cell)),
            _ => cell.push(c),
        }
    }
    cells.push(cell);
    (!quoted).then_some(cells)
}

/// The market of [`COT_MARKETS`] of a name.
pub(crate) fn market_named(name: &str) -> Option<&'static str> {
    COT_MARKETS
        .iter()
        .find_map(|(market, _)| (*market == name).then_some(*market))
}

/// A market's place in [`COT_MARKETS`].
fn market_order(market: &str) -> usize {
    COT_MARKETS
        .iter()
        .position(|(name, _)| *name == market)
        .expect("a market of COT_MARKETS")
}

/// Whether two rows tell the same values.
fn same(a: &CotValues, b: &CotValues) -> bool {
    a.iter().zip(b).all(|(a, b)| match (a, b) {
        (Some(a), Some(b)) => a.to_bits() == b.to_bits(),
        (None, None) => true,
        _ => false,
    })
}

/// A cell of contracts: a finite number not below zero, or none told (empty, `.`).
fn value_of(cell: &str) -> Option<Option<f64>> {
    if cell.is_empty() || cell == "." {
        return Some(None);
    }
    cell.parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(Some)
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

    /// A yearly text file of the Traders in Financial Futures report: quoted names, padded
    /// codes' cells, other markets among the rows.
    const TFF: &str = "\"Market_and_Exchange_Names\",\"As_of_Date_In_Form_YYMMDD\",\"Report_Date_as_YYYY-MM-DD\",\"CFTC_Contract_Market_Code\",\"Open_Interest_All\",\"Dealer_Positions_Long_All\",\"Dealer_Positions_Short_All\",\"Asset_Mgr_Positions_Long_All\",\"Asset_Mgr_Positions_Short_All\",\"Lev_Money_Positions_Long_All\",\"Lev_Money_Positions_Short_All\",\"FutOnly_or_Combined\"\n\
\"JAPANESE YEN - CHICAGO MERCANTILE EXCHANGE \",240109,2024-01-09,\"097741\",1000,10,20,30,40,50,60,\"FutOnly\"\n\
\"MILK, Class III - CHICAGO MERCANTILE EXCHANGE\",240109,2024-01-09,\"052641\",9,9,9,9,9,9,9,\"FutOnly\"\n\
\"JAPANESE YEN - CHICAGO MERCANTILE EXCHANGE \",240102,2024-01-02,\"097741\",900,11,21,31,41,51,61,\"FutOnly\"\n";

    /// A yearly text file of the Legacy report: headings with blanks and brackets.
    const LEGACY: &str = "\"Market and Exchange Names\",\"As of Date in Form YYMMDD\",\"As of Date in Form YYYY-MM-DD\",\"CFTC Contract Market Code\",\"Open Interest (All)\",\"Noncommercial Positions-Long (All)\",\"Noncommercial Positions-Short (All)\",\"Noncommercial Positions-Spreading (All)\",\"Commercial Positions-Long (All)\",\"Commercial Positions-Short (All)\",\"Noncommercial Positions-Long (Old)\"\n\
\"JAPANESE YEN - CHICAGO MERCANTILE EXCHANGE\",240109,2024-01-09,097741,1000,100,200,5,300,400,1\n\
\"EUROPEAN CURRENCY UNIT - INTERNATIONAL MONETARY MARKET\",860115,1986-01-15,099741,5,1,2,0,3,4,1\n\
\"EURO FX - CHICAGO MERCANTILE EXCHANGE\",240109,2024-01-09,099741,2000,110,210,5,310,410,1\n";

    /// The older files of the Traders in Financial Futures report head the date
    /// `Report_Date_as_MM_DD_YYYY` and write it month first, the bundle of years with a time
    /// of day after it: they tell the same rows as the newer form.
    #[test]
    fn the_older_forms_of_the_date_are_read() {
        let newer = {
            let mut cot = Cot::default();
            cot.import(TFF, CotKnown::History).unwrap();
            cot
        };
        for (first, second) in [
            ("1/9/2024", "01/02/2024"),
            ("01/09/2024 12:00:00 AM", "1/2/2024 12:00:00 AM"),
        ] {
            let text = TFF
                .replace("Report_Date_as_YYYY-MM-DD", "Report_Date_as_MM_DD_YYYY")
                .replace("2024-01-09", first)
                .replace("2024-01-02", second);
            let mut cot = Cot::default();
            let imported = cot.import(&text, CotKnown::History).unwrap();
            assert_eq!((imported.added, imported.other_markets), (2, 1));
            assert_eq!(cot.text(), newer.text());
        }
        for date in [
            "13/9/2024",
            "1/32/2024",
            "1/9/24",
            "1/9",
            "1/9/2024/5",
            "a/9/2024",
        ] {
            let text = TFF
                .replace("Report_Date_as_YYYY-MM-DD", "Report_Date_as_MM_DD_YYYY")
                .replace("2024-01-09", date);
            let refused = Cot::default().import(&text, CotKnown::History).unwrap_err();
            assert!(
                refused.starts_with("2 行目が読めません"),
                "{date}: {refused}"
            );
        }
        assert_eq!(
            report_date("2024-01-09T00:00:00.000"),
            Some(day("2024-01-09"))
        );
        assert_eq!(report_date("2024-01-09"), Some(day("2024-01-09")));
        assert_eq!(report_date(""), None);
    }

    /// A file that heads the date both ways is read by the year first one.
    #[test]
    fn the_year_first_date_is_read_when_a_file_gives_both() {
        let text = TFF
            .replace(
                "\"As_of_Date_In_Form_YYMMDD\"",
                "\"Report_Date_as_MM_DD_YYYY\"",
            )
            .replace(",240109,", ",03/03/2023,")
            .replace(",240102,", ",03/04/2023,");
        let mut both = Cot::default();
        both.import(&text, CotKnown::History).unwrap();
        let mut newer = Cot::default();
        newer.import(TFF, CotKnown::History).unwrap();
        assert_eq!(both.text(), newer.text());
    }

    /// The two reports of a date fill one row; the history is known a week after its date;
    /// other markets and the code of the euro before the euro are left.
    #[test]
    fn the_two_reports_of_a_date_fill_one_row() {
        let mut cot = Cot::default();
        let tff = cot.import(TFF, CotKnown::History).unwrap();
        assert_eq!(
            (tff.added, tff.changed, tff.already, tff.other_markets),
            (2, 0, 0, 1)
        );
        let legacy = cot.import(LEGACY, CotKnown::History).unwrap();
        assert_eq!(
            (
                legacy.added,
                legacy.changed,
                legacy.already,
                legacy.other_markets
            ),
            (1, 1, 0, 1)
        );
        assert_eq!(cot.through(), Some(day("2024-01-09")));
        // Before the day known: nothing; from it: the row with both reports' columns.
        assert_eq!(cot.reports("JPY", day("2024-01-08")), []);
        let early = cot.reports("JPY", day("2024-01-09"));
        assert_eq!(early.len(), 1);
        assert_eq!(early[0].date, day("2024-01-02"));
        assert_eq!(early[0].known, day("2024-01-09"));
        let read = cot.reports("JPY", day("2024-01-16"));
        assert_eq!(read.len(), 2);
        assert_eq!(
            read[1].values,
            [
                Some(1000.0),
                Some(100.0),
                Some(200.0),
                Some(300.0),
                Some(400.0),
                Some(10.0),
                Some(20.0),
                Some(30.0),
                Some(40.0),
                Some(50.0),
                Some(60.0),
            ]
        );
        // The earlier date has the one report's columns only.
        assert_eq!(read[0].values[1], None);
        assert_eq!(read[0].values[9], Some(51.0));
        let euro = cot.reports("EUR", day("2099-01-01"));
        assert_eq!(euro.len(), 1);
        assert_eq!(euro[0].values[0], Some(2000.0));
        assert_eq!(cot.reports("XXX", day("2099-01-01")), []);
        // The latest report read at a day, and what is kept of each market.
        assert_eq!(cot.at("JPY", day("2024-01-08")), None);
        assert_eq!(
            cot.at("JPY", day("2024-01-15")).map(|r| r.date),
            Some(day("2024-01-02"))
        );
        assert_eq!(cot.at("JPY", day("2024-01-16")), Some(&read[1]));
        assert_eq!(cot.at("XXX", day("2099-01-01")), None);
        // The report before it: none while one report is known.
        assert_eq!(cot.before("JPY", day("2024-01-15")), None);
        assert_eq!(cot.before("JPY", day("2024-01-16")), Some(&read[0]));
        assert_eq!(cot.before("EUR", day("2099-01-01")), None);
        assert_eq!(
            cot.span(),
            [
                ("EUR", day("2024-01-09"), day("2024-01-09")),
                ("JPY", day("2024-01-02"), day("2024-01-09")),
            ]
        );
        assert_eq!(Cot::market_of("USD"), Some("DXY"));
        assert_eq!(Cot::market_of("JPY"), Some("JPY"));
        assert_eq!(Cot::market_of("SEK"), None);

        // The file's own text is read back as it was, and the same files add nothing.
        let again = Cot::parse(&cot.text()).unwrap();
        assert_eq!(again, cot);
        let mut again = again;
        let tff = again
            .import(TFF, CotKnown::From(day("2024-03-01")))
            .unwrap();
        let legacy = again
            .import(LEGACY, CotKnown::From(day("2024-03-01")))
            .unwrap();
        assert_eq!((tff.added, tff.changed, tff.already), (0, 0, 2));
        assert_eq!((legacy.added, legacy.changed, legacy.already), (0, 0, 2));
        assert_eq!(again, cot);
        let own = again.import(&cot.text(), CotKnown::History).unwrap();
        assert_eq!((own.added, own.changed), (0, 0));
    }

    /// The reports of a data root are read by the days they came out on: from the day after
    /// that day, however much earlier or later the row's own `known` is, and a report of a
    /// date with no record is not read. The rows kept and written stay as they are.
    #[test]
    fn a_report_is_read_from_the_day_after_it_came_out_and_not_without_that_record() {
        let mut cot = Cot::default();
        cot.import(TFF, CotKnown::History).unwrap();
        let written = cot.text();
        let mut released = CotReleased::default();
        let record = "date,released,source\n2024-01-02,2024-01-05,https://example.invalid/a\n";
        assert_eq!(released.add(record), Ok((1, 0)));
        let read = cot.clone().released_by(released.clone());
        assert_eq!(read.text(), written);
        assert_eq!(read.reports("JPY", day("2024-01-05")), []);
        let early = read.reports("JPY", day("2024-01-06"));
        assert_eq!(
            early.iter().map(|r| (r.date, r.known)).collect::<Vec<_>>(),
            [(day("2024-01-02"), day("2024-01-06"))]
        );
        // The report of 01-09 has no record: never read, and said so.
        assert_eq!(
            read.at("JPY", day("2030-01-01")).map(|r| r.date),
            Some(day("2024-01-02"))
        );
        assert_eq!(read.before("JPY", day("2030-01-01")), None);
        assert_eq!(read.unreleased(), [day("2024-01-09")]);
        assert!(
            read.span()
                .iter()
                .all(|(_, first, last)| (*first, *last) == (day("2024-01-02"), day("2024-01-02")))
        );
        assert_eq!(cot.unreleased(), []);
        // A report that came out weeks late is not read in between (a week after its date
        // it was not out yet).
        let late = "date,released,source\n2024-01-09,2024-02-20,https://example.invalid/b\n";
        assert_eq!(released.add(late), Ok((1, 0)));
        let read = cot.clone().released_by(released.clone());
        assert_eq!(
            read.at("JPY", day("2024-02-20")).map(|r| r.date),
            Some(day("2024-01-02"))
        );
        assert_eq!(
            read.at("JPY", day("2024-02-21")).map(|r| (r.date, r.known)),
            Some((day("2024-01-09"), day("2024-02-21")))
        );
        assert_eq!(
            read.before("JPY", day("2024-02-21")).map(|r| r.date),
            Some(day("2024-01-02"))
        );
        assert_eq!(read.unreleased(), []);
        // A report told differently later is read from its own day, not before the record's.
        let mut revised = cot.clone();
        revised
            .import(
                &TFF.replace(",1000,10,20,", ",1000,15,20,"),
                CotKnown::From(day("2024-03-01")),
            )
            .unwrap();
        let read = revised.released_by(released.clone());
        let rows: Vec<Date> = read
            .reports("JPY", day("2024-03-01"))
            .iter()
            .map(|r| r.known)
            .collect();
        assert!(rows.contains(&day("2024-03-01")), "{rows:?}");
        assert_eq!(
            read.reports("JPY", day("2024-02-29")),
            cot.clone()
                .released_by(released.clone())
                .reports("JPY", day("2024-02-29"))
        );

        // The records: the same again adds nothing, another day of a date is refused, as
        // are a day before the date and a row without a source; the text reads back.
        let kept = released.clone();
        assert_eq!(released.add(record), Ok((0, 1)));
        for refused in [
            "date,released,source\n2024-01-02,2024-01-08,https://example.invalid/c\n",
            "date,released,source\n2024-01-16,2024-01-15,https://example.invalid/c\n",
            "date,released,source\n2024-01-16,2024-01-19,\n",
            "date,released\n2024-01-16,2024-01-19\n",
        ] {
            assert!(released.add(refused).is_err(), "{refused}");
            assert_eq!(released, kept);
        }
        let mut again = CotReleased::default();
        assert_eq!(again.add(&released.text()), Ok((2, 0)));
        assert_eq!(again, released);
        // A report an import saw first: recorded with that day, once.
        assert!(released.observe(day("2024-01-16"), day("2024-01-20")));
        assert!(!released.observe(day("2024-01-16"), day("2024-01-25")));
        assert_eq!(released.of(day("2024-01-16")), Some(day("2024-01-20")));
        assert!(
            released
                .text()
                .ends_with("2024-01-16,2024-01-20,observed 2024-01-20\n")
        );
    }

    /// The two reports of a date imported one after the other (two rows of the date, the
    /// second with both reports' columns) are both read from the day after the date came
    /// out: the second is not held to the first's `known`.
    #[test]
    fn the_second_report_of_a_date_is_read_from_the_same_day_as_the_first() {
        for known in [CotKnown::History, CotKnown::From(day("2024-01-05"))] {
            let mut cot = Cot::default();
            cot.import(LEGACY, known).unwrap();
            cot.import(TFF, known).unwrap();
            let both = cot
                .rows()
                .iter()
                .rfind(|row| row.date == day("2024-01-02") && row.market == "JPY")
                .unwrap()
                .values;
            let mut released = CotReleased::default();
            released
                .add("date,released,source\n2024-01-02,2024-01-05,https://example.invalid/a\n")
                .unwrap();
            let read = cot.released_by(released);
            assert_eq!(read.at("JPY", day("2024-01-05")), None);
            let row = read.at("JPY", day("2024-01-06")).unwrap();
            assert_eq!((row.known, row.values), (day("2024-01-06"), both));
        }
    }

    /// A day a text of the file's own form carries for a row does not make the row known
    /// before the import says a row of that date may be; a later day of its own is kept.
    #[test]
    fn a_day_the_text_carries_is_kept_only_where_it_is_later_than_the_imports() {
        let mut cot = Cot::default();
        cot.import(TFF, CotKnown::History).unwrap();
        let known = |own: &str, known: CotKnown| {
            let text = cot.text().replace(",2024-01-16,", &format!(",{own},"));
            assert_ne!(text, cot.text());
            let mut read = Cot::default();
            read.import(&text, known).unwrap();
            read.rows()
                .iter()
                .find(|row| row.date == day("2024-01-09"))
                .unwrap()
                .known
        };
        assert_eq!(known("2024-01-01", CotKnown::History), day("2024-01-16"));
        assert_eq!(
            known("2024-01-01", CotKnown::From(day("2024-02-02"))),
            day("2024-02-02")
        );
        assert_eq!(
            known("2024-03-01", CotKnown::From(day("2024-02-02"))),
            day("2024-03-01")
        );
    }

    /// A report told differently later is a further row known later: a reading of a day
    /// before it does not change. A new report is known from the day the import says.
    #[test]
    fn a_report_told_differently_is_a_further_row() {
        let mut cot = Cot::default();
        cot.import(TFF, CotKnown::History).unwrap();
        let before = cot.reports("JPY", day("2024-02-01"));
        let revised = TFF.replace(",1000,10,20,", ",1000,15,20,").replace(
            "\"JAPANESE YEN - CHICAGO MERCANTILE EXCHANGE \",240102,2024-01-02,\"097741\",900,11,21,31,41,51,61,\"FutOnly\"\n",
            "\"JAPANESE YEN - CHICAGO MERCANTILE EXCHANGE \",240116,2024-01-16,\"097741\",950,12,22,32,42,52,62,\"FutOnly\"\n",
        );
        let imported = cot
            .import(&revised, CotKnown::From(day("2024-03-01")))
            .unwrap();
        assert_eq!((imported.added, imported.changed), (1, 1));
        assert_eq!(cot.reports("JPY", day("2024-02-01")), before);
        let after = cot.reports("JPY", day("2024-03-01"));
        assert_eq!(after.len(), 3);
        assert_eq!(after[1].values[5], Some(15.0));
        assert_eq!(after[1].known, day("2024-03-01"));
        assert_eq!(after[2].date, day("2024-01-16"));
        assert_eq!(after[2].known, day("2024-03-01"));
        // The latest report is the one of the latest date, as it was told last by the day.
        assert_eq!(
            cot.at("JPY", day("2024-02-29")).map(|r| r.values[5]),
            Some(Some(10.0))
        );
        assert_eq!(cot.at("JPY", day("2024-03-01")), Some(&after[2]));
        // The one before it likewise: the report of 01-09 as it was told last by the day.
        assert_eq!(
            cot.before("JPY", day("2024-02-29")).map(|r| r.date),
            Some(day("2024-01-02"))
        );
        assert_eq!(cot.before("JPY", day("2024-03-01")), Some(&after[1]));
    }

    /// The public reporting site's CSV (lower-case headings, some without `_all`, a time of
    /// day after the date) is read as well.
    #[test]
    fn the_public_reporting_sites_csv_is_read() {
        let text = "report_date_as_yyyy_mm_dd,cftc_contract_market_code,open_interest_all,lev_money_positions_long,lev_money_positions_short,noncomm_positions_long_all\n\
2024-01-09T00:00:00.000,232741,700,7,8,9\n";
        let mut cot = Cot::default();
        let imported = cot.import(text, CotKnown::History).unwrap();
        assert_eq!(imported.added, 1);
        let read = cot.reports("AUD", day("2024-01-16"));
        assert_eq!(read[0].values[0], Some(700.0));
        assert_eq!(read[0].values[1], Some(9.0));
        assert_eq!(
            (read[0].values[9], read[0].values[10]),
            (Some(7.0), Some(8.0))
        );
    }

    /// What is not one of the files is told, and nothing is added.
    #[test]
    fn a_text_that_is_not_one_of_the_files_is_refused() {
        let mut cot = Cot::default();
        for (text, part) in [
            ("a,b\n1,2\n", "見出し"),
            (
                "Report_Date_as_YYYY-MM-DD,CFTC_Contract_Market_Code,Traders_Tot_All\n",
                "建玉の列",
            ),
            (&TFF.replace("\"FutOnly\"", "\"Combined\"")[..], "先物だけ"),
            (
                &TFF.replace(",1000,10,", ",1000,-1,")[..],
                "行目が読めません",
            ),
            (&TFF.replace("2024-01-09", "2024-01-02")[..], "行が2つ"),
            (
                &TFF.replace("\"FutOnly\"\n", "\"FutOnly\n")[..],
                "行目が読めません",
            ),
        ] {
            let error = cot.import(text, CotKnown::History).unwrap_err();
            assert!(error.contains(part), "{error}");
            assert_eq!(cot, Cot::default());
        }
        assert!(Cot::parse("date,market\n").is_err());
        assert!(
            Cot::parse(&format!(
                "{}\n2024-01-09,XXX,2024-01-16,,,,,,,,,,,\n",
                heading()
            ))
            .is_err()
        );
    }
}
