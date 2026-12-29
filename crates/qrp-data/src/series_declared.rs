//! The series kept beside the Data Plane (`<data_root>/series/*.csv`: the policy rates, the
//! ECB's reference rates, the CFTC's reports and the days they came out on) as declared
//! relations of the Data Plane (docs/spec/data.md §4.24): a copy of each file, row for row,
//! that a view reads in the file's place while the two tell the same.
//!
//! The files stay what an import writes. [`sync`] adds the rows a file tells and its
//! relation does not, reads the relation back, and records the file's length and the SHA-256
//! of its bytes (`series/declared.json`) only when the relation read back equals the file. A
//! view reads a relation while the file is the one recorded, and the file otherwise: after
//! an import the file is another, so its readers read the file until the next [`sync`]. What a
//! reader holds in memory ([`PolicyRates`], [`FxReference`], [`Cot`]) is the same either way.
//!
//! A row's `known` (the first UTC day it may be read) is the relation's `usable_from`, the
//! day's first instant, read from that instant itself ([`Availability::Instant`]).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

use crate::cot::{COT_COLUMNS, CotValues, market_named};
use crate::declared::{
    Availability, Declaration, Declared, DeclaredField, DeclaredRow, FieldKind, FieldValue,
    PeriodKind,
};
use crate::error::{Error, Result};
use crate::policy_rate::currency_of;
use crate::{
    Cot, CotReleased, CotRow, DataPlane, Date, FxReference, PolicyRates, Publication, RateRow,
    ReferenceRow, View,
};

const DAY_MICROS: i64 = 86_400_000_000;

/// The file that records, per series file, what it was when its relation last told the
/// same.
const SYNCED_FILE: &str = "declared.json";

/// The one entity of the relations whose rows are of no entity of their own.
const EUR: &str = "EUR";
const REPORTS: &str = "reports";

/// A series file that has a declared relation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BuiltinSeries {
    PolicyRate,
    FxReference,
    Cot,
    CotReleased,
}

impl BuiltinSeries {
    pub const ALL: [BuiltinSeries; 4] = [
        BuiltinSeries::PolicyRate,
        BuiltinSeries::FxReference,
        BuiltinSeries::Cot,
        BuiltinSeries::CotReleased,
    ];

    /// The file's name under `series/`.
    pub fn file(self) -> &'static str {
        match self {
            BuiltinSeries::PolicyRate => "policy_rate.csv",
            BuiltinSeries::FxReference => "fx_ref_ecb.csv",
            BuiltinSeries::Cot => "cot.csv",
            BuiltinSeries::CotReleased => "cot_released.csv",
        }
    }

    /// The relation's name: the built-in source's id ([`crate::BUILTIN_SOURCES`]), the
    /// dataset and the version.
    pub fn relation(self) -> &'static str {
        match self {
            BuiltinSeries::PolicyRate => "bis.policy_rate.v1",
            BuiltinSeries::FxReference => "ecb.fx_ref.v1",
            BuiltinSeries::Cot => "cftc.cot.v1",
            BuiltinSeries::CotReleased => "cftc.cot_released.v1",
        }
    }

    fn path(self, data_root: &Path) -> PathBuf {
        data_root.join("series").join(self.file())
    }

    /// What the file is now: its length and the SHA-256 of its bytes (a file that is not
    /// there: of no bytes).
    fn told(self, data_root: &Path) -> io::Result<Told> {
        let bytes = match std::fs::read(self.path(data_root)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        let digest = sha256_of(&bytes)?;
        let mut sha256 = String::with_capacity(64);
        for byte in digest {
            write!(sha256, "{byte:02x}").expect("a string takes what is written to it");
        }
        Ok(Told {
            length: bytes.len() as u64,
            sha256,
        })
    }
}

fn declaration(
    series: BuiltinSeries,
    entity: &str,
    fields: Vec<(String, FieldKind, Option<&str>)>,
) -> Declaration {
    let (provider, rest) = series
        .relation()
        .split_once('.')
        .expect("a relation's name has its source first");
    let dataset = rest.strip_suffix(".v1").expect("version 1");
    Declaration {
        provider: provider.to_owned(),
        dataset: dataset.to_owned(),
        schema_version: 1,
        entity: entity.to_owned(),
        period: PeriodKind::Date,
        fields: fields
            .into_iter()
            .map(|(name, kind, unit)| DeclaredField {
                name,
                kind,
                unit: unit.map(str::to_owned),
            })
            .collect(),
        availability: Availability::Instant,
        sealed: false,
    }
}

fn policy_rate_declaration() -> Declaration {
    declaration(
        BuiltinSeries::PolicyRate,
        "currency",
        vec![(
            "percent".to_owned(),
            FieldKind::Decimal,
            Some("percent_per_year"),
        )],
    )
}

/// One field a currency of the file, in the file's order (a currency the file gains later
/// is a field added at the end).
fn fx_reference_declaration(currencies: &[String]) -> Declaration {
    declaration(
        BuiltinSeries::FxReference,
        "currency",
        currencies
            .iter()
            .map(|currency| (currency.to_ascii_lowercase(), FieldKind::Decimal, None))
            .collect(),
    )
}

fn cot_declaration() -> Declaration {
    declaration(
        BuiltinSeries::Cot,
        "market",
        COT_COLUMNS
            .iter()
            .map(|(name, _)| ((*name).to_owned(), FieldKind::Decimal, Some("contracts")))
            .collect(),
    )
}

fn cot_released_declaration() -> Declaration {
    declaration(
        BuiltinSeries::CotReleased,
        "custom",
        vec![
            (
                "released".to_owned(),
                FieldKind::Integer,
                Some("days_since_1970"),
            ),
            ("source".to_owned(), FieldKind::Text, None),
        ],
    )
}

fn instant(day: Date) -> i64 {
    i64::from(day.0) * DAY_MICROS
}

fn day_of(micros: Option<i64>, relation: &str) -> std::result::Result<Date, String> {
    micros
        .filter(|micros| micros % DAY_MICROS == 0)
        .and_then(|micros| i32::try_from(micros / DAY_MICROS).ok())
        .map(Date)
        .ok_or_else(|| format!("{relation}: a row is not readable from the start of a day"))
}

fn date_of(period: i64, relation: &str) -> std::result::Result<Date, String> {
    i32::try_from(period)
        .map(Date)
        .map_err(|_| format!("{relation}: a row's day is out of range"))
}

fn decimals(values: impl IntoIterator<Item = Option<f64>>) -> Vec<Option<FieldValue>> {
    values
        .into_iter()
        .map(|value| value.map(FieldValue::Decimal))
        .collect()
}

/// The stamps of the rows one [`sync`] adds.
#[derive(Clone, Copy)]
struct Stamp {
    fetched_at: i64,
    batch: u64,
}

impl Stamp {
    fn row(
        self,
        entity: &str,
        date: Date,
        usable_from: i64,
        fields: Vec<Option<FieldValue>>,
    ) -> DeclaredRow {
        DeclaredRow {
            entity: entity.to_owned(),
            period: i64::from(date.0),
            period_end: None,
            published_at: None,
            fetched_at: self.fetched_at,
            batch: self.batch,
            usable_from: Some(usable_from),
            fields,
        }
    }
}

/// The policy rates a relation holds.
pub(crate) fn policy_rates(declared: Declared<'_>) -> std::result::Result<PolicyRates, String> {
    let name = BuiltinSeries::PolicyRate.relation();
    let mut rows = Vec::with_capacity(declared.rows());
    for chunk in declared.all() {
        let percent = chunk.decimals(0);
        for i in 0..chunk.len() {
            let currency = currency_of(chunk.entity(i))
                .ok_or_else(|| format!("{name}: a row of no currency kept"))?;
            rows.push((
                currency,
                RateRow {
                    date: date_of(chunk.period(i), name)?,
                    percent: percent.get(i),
                    known: day_of(chunk.usable_from(i), name)?,
                },
            ));
        }
    }
    Ok(PolicyRates::from_rows(rows))
}

/// The reference rates a relation holds.
pub(crate) fn fx_reference(declared: Declared<'_>) -> std::result::Result<FxReference, String> {
    let name = BuiltinSeries::FxReference.relation();
    let currencies: Vec<String> = declared
        .declaration()
        .fields
        .iter()
        .map(|field| field.name.to_ascii_uppercase())
        .collect();
    let mut rows = Vec::with_capacity(declared.rows());
    for chunk in declared.all() {
        let columns: Vec<_> = (0..currencies.len())
            .map(|field| chunk.decimals(field))
            .collect();
        for i in 0..chunk.len() {
            rows.push(ReferenceRow {
                date: date_of(chunk.period(i), name)?,
                known: day_of(chunk.usable_from(i), name)?,
                per_eur: columns.iter().map(|column| column.get(i)).collect(),
            });
        }
    }
    Ok(FxReference::from_rows(currencies, rows))
}

/// The reports a relation holds, each read by its own `known`.
fn cot_rows(declared: Declared<'_>) -> std::result::Result<Vec<CotRow>, String> {
    let name = BuiltinSeries::Cot.relation();
    let mut rows = Vec::with_capacity(declared.rows());
    for chunk in declared.all() {
        let columns: Vec<_> = (0..COT_COLUMNS.len())
            .map(|field| chunk.decimals(field))
            .collect();
        for i in 0..chunk.len() {
            let mut values: CotValues = [None; COT_COLUMNS.len()];
            for (value, column) in values.iter_mut().zip(&columns) {
                *value = column.get(i);
            }
            rows.push(CotRow {
                date: date_of(chunk.period(i), name)?,
                market: market_named(chunk.entity(i))
                    .ok_or_else(|| format!("{name}: a row of no market kept"))?,
                known: day_of(chunk.usable_from(i), name)?,
                values,
            });
        }
    }
    Ok(rows)
}

/// The days the reports came out on that a relation holds.
fn cot_released(declared: Declared<'_>) -> std::result::Result<CotReleased, String> {
    let name = BuiltinSeries::CotReleased.relation();
    let mut days = BTreeMap::new();
    for chunk in declared.all() {
        for i in 0..chunk.len() {
            let (Some(FieldValue::Integer(released)), Some(FieldValue::Text(source))) =
                (chunk.value(0, i), chunk.value(1, i))
            else {
                return Err(format!("{name}: a row without its day or its source"));
            };
            let date = date_of(chunk.period(i), name)?;
            if days
                .insert(date, (date_of(released, name)?, source))
                .is_some()
            {
                return Err(format!("{name}: two rows of one date"));
            }
        }
    }
    Ok(CotReleased::from_days(days))
}

/// The reports of a view's relations, read by the days they came out on (as
/// [`Cot::open`] reads the files).
pub(crate) fn cot(
    reports: Option<Declared<'_>>,
    released: Option<Declared<'_>>,
) -> std::result::Result<Cot, String> {
    let rows = reports.map(cot_rows).transpose()?.unwrap_or_default();
    let released = released.map(cot_released).transpose()?.unwrap_or_default();
    Ok(Cot::from_rows(rows).released_by(released))
}

/// What a series file was when its relation told the same.
#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Debug)]
struct Told {
    length: u64,
    /// The SHA-256 of the file's bytes, in hex: a file put back with other bytes of the
    /// same length is not the file recorded.
    sha256: String,
}

/// An entry of the record.
#[derive(serde::Serialize, serde::Deserialize, Clone, PartialEq, Debug)]
#[serde(untagged)]
enum Recorded {
    Told(Told),
    /// The form before 2026-12-15, the length alone: the data root is followed, and no file
    /// is taken to be the one recorded until [`sync`] records it again.
    Length(u64),
}

impl Recorded {
    fn is(&self, told: &Told) -> bool {
        matches!(self, Recorded::Told(recorded) if recorded == told)
    }
}

/// The record: per file's name, what the file was when its relation told the same.
fn recorded(data_root: &Path) -> BTreeMap<String, Recorded> {
    crate::fsys::read_replaced(&data_root.join("series").join(SYNCED_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn record(data_root: &Path, files: &BTreeMap<String, Recorded>) -> io::Result<()> {
    let path = data_root.join("series").join(SYNCED_FILE);
    std::fs::create_dir_all(path.parent().expect("a file in series/"))?;
    let text = serde_json::to_vec_pretty(files).expect("a map of numbers and strings");
    crate::store::write_atomically(&path, &text)
}

/// Whether each of `series` is read from its relation: the file is the one recorded, by its
/// length and its bytes' SHA-256 (a file that is not there: one of no bytes).
fn told_the_same(data_root: &Path, series: &[BuiltinSeries]) -> bool {
    let recorded = recorded(data_root);
    series.iter().all(|series| {
        matches!(
            (recorded.get(series.file()), series.told(data_root)),
            (Some(recorded), Ok(told)) if recorded.is(&told)
        )
    })
}

/// The policy rates of `view`'s relation, when the file of `data_root` tells the same.
pub(crate) fn view_policy_rates(view: &View, data_root: &Path) -> Option<PolicyRates> {
    let series = BuiltinSeries::PolicyRate;
    let declared = view.declared(series.relation())?;
    told_the_same(data_root, &[series])
        .then(|| policy_rates(declared).ok())
        .flatten()
}

/// The reference rates of `view`'s relation, when the file of `data_root` tells the same.
pub(crate) fn view_fx_reference(view: &View, data_root: &Path) -> Option<FxReference> {
    let series = BuiltinSeries::FxReference;
    let declared = view.declared(series.relation())?;
    told_the_same(data_root, &[series])
        .then(|| fx_reference(declared).ok())
        .flatten()
}

/// The reports of `view`'s relations, when the two files of `data_root` tell the same.
pub(crate) fn view_cot(view: &View, data_root: &Path) -> Option<Cot> {
    let reports = view.declared(BuiltinSeries::Cot.relation())?;
    told_the_same(data_root, &[BuiltinSeries::Cot, BuiltinSeries::CotReleased])
        .then(|| {
            cot(
                Some(reports),
                view.declared(BuiltinSeries::CotReleased.relation()),
            )
            .ok()
        })
        .flatten()
}

/// What [`sync`] found and did for one file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SeriesSynced {
    pub series: BuiltinSeries,
    /// The rows the file tells.
    pub file_rows: usize,
    /// The rows the relation held before.
    pub held: usize,
    /// The rows of the file the relation did not hold: added, or to be added (`dry_run`).
    pub added: usize,
    /// Whether the relation is read in the file's place from now on (`dry_run`: whether it
    /// was before).
    pub read: bool,
}

/// What a file tells and what its relation is to hold, as rows that are compared.
struct Side {
    series: BuiltinSeries,
    declaration: Declaration,
    file_rows: usize,
    held: usize,
    /// The file's rows the relation does not hold.
    missing: Vec<(String, Date, i64, Vec<Option<FieldValue>>)>,
}

fn corrupt(message: String) -> Error {
    Error::Corrupt(message)
}

fn file_error(series: BuiltinSeries, error: &io::Error) -> Error {
    corrupt(format!("series/{}: {error}", series.file()))
}

/// The rows of `file` that `held` does not have; an error when `held` has a row the file
/// does not tell (the file is not the whole any more: nothing is added to such a relation).
/// Rows are looked up by `key` (what a row is of), so that the work grows with the rows and
/// not with their square.
fn missing<R: PartialEq + Clone, K: Ord>(
    series: BuiltinSeries,
    file: &[R],
    held: &[R],
    key: impl Fn(&R) -> K,
) -> Result<Vec<R>> {
    let by_key = |rows: &[R]| {
        let mut of: BTreeMap<K, Vec<usize>> = BTreeMap::new();
        for (i, row) in rows.iter().enumerate() {
            of.entry(key(row)).or_default().push(i);
        }
        of
    };
    let (in_file, in_held) = (by_key(file), by_key(held));
    let has = |index: &BTreeMap<K, Vec<usize>>, rows: &[R], row: &R| {
        index
            .get(&key(row))
            .is_some_and(|at| at.iter().any(|i| rows[*i] == *row))
    };
    if held.iter().any(|row| !has(&in_file, file, row)) {
        return Err(corrupt(format!(
            "{} holds a row that series/{} does not tell",
            series.relation(),
            series.file()
        )));
    }
    Ok(file
        .iter()
        .filter(|row| !has(&in_held, held, row))
        .cloned()
        .collect())
}

fn sides(view: &View, data_root: &Path) -> Result<Vec<Side>> {
    let told = |error: String| corrupt(error);
    let mut sides = Vec::new();

    let series = BuiltinSeries::PolicyRate;
    let file = PolicyRates::open(data_root).map_err(|error| file_error(series, &error))?;
    let held = view
        .declared(series.relation())
        .map(policy_rates)
        .transpose()
        .map_err(told)?
        .unwrap_or_default();
    let (file_rows, held_rows): (Vec<_>, Vec<_>) = (file.each().collect(), held.each().collect());
    sides.push(Side {
        series,
        declaration: policy_rate_declaration(),
        file_rows: file_rows.len(),
        held: held_rows.len(),
        missing: missing(series, &file_rows, &held_rows, |(currency, row)| {
            (*currency, row.date)
        })?
        .into_iter()
        .map(|(currency, row)| {
            (
                currency.to_owned(),
                row.date,
                instant(row.known),
                decimals([row.percent]),
            )
        })
        .collect(),
    });

    let series = BuiltinSeries::FxReference;
    let file = FxReference::open(data_root).map_err(|error| file_error(series, &error))?;
    let held = view
        .declared(series.relation())
        .map(fx_reference)
        .transpose()
        .map_err(told)?
        .unwrap_or_default();
    let width = file.currencies().len();
    if !file.currencies().starts_with(held.currencies()) {
        return Err(corrupt(format!(
            "{} has currencies in another order than series/{}",
            series.relation(),
            series.file()
        )));
    }
    // A row held from before the file gained a currency tells nothing of it.
    let widened: Vec<ReferenceRow> = held
        .rows()
        .iter()
        .map(|row| {
            let mut row = row.clone();
            row.per_eur.resize(width, None);
            row
        })
        .collect();
    sides.push(Side {
        series,
        declaration: fx_reference_declaration(file.currencies()),
        file_rows: file.rows().len(),
        held: widened.len(),
        missing: missing(series, file.rows(), &widened, |row| row.date)?
            .into_iter()
            .map(|row| {
                (
                    EUR.to_owned(),
                    row.date,
                    instant(row.known),
                    decimals(row.per_eur),
                )
            })
            .collect(),
    });

    let series = BuiltinSeries::Cot;
    let file = crate::fsys::read_replaced_to_string(&series.path(data_root))
        .map(Some)
        .or_else(|error| {
            (error.kind() == io::ErrorKind::NotFound)
                .then_some(None)
                .ok_or(error)
        })
        .map_err(|error| file_error(series, &error))?
        .map(|text| Cot::parse(&text))
        .transpose()
        .map_err(told)?
        .unwrap_or_default();
    let held = view
        .declared(series.relation())
        .map(cot_rows)
        .transpose()
        .map_err(told)?
        .unwrap_or_default();
    sides.push(Side {
        series,
        declaration: cot_declaration(),
        file_rows: file.rows().len(),
        held: held.len(),
        missing: missing(series, file.rows(), &held, |row| (row.date, row.market))?
            .into_iter()
            .map(|row| {
                (
                    row.market.to_owned(),
                    row.date,
                    instant(row.known),
                    decimals(row.values),
                )
            })
            .collect(),
    });

    let series = BuiltinSeries::CotReleased;
    let file = CotReleased::open(data_root).map_err(|error| file_error(series, &error))?;
    let held = view
        .declared(series.relation())
        .map(cot_released)
        .transpose()
        .map_err(told)?
        .unwrap_or_default();
    let rows = |released: &CotReleased| -> Vec<(Date, (Date, String))> {
        released
            .days()
            .iter()
            .map(|(date, day)| (*date, day.clone()))
            .collect()
    };
    let (file_rows, held_rows) = (rows(&file), rows(&held));
    sides.push(Side {
        series,
        declaration: cot_released_declaration(),
        file_rows: file_rows.len(),
        held: held_rows.len(),
        missing: missing(series, &file_rows, &held_rows, |(date, _)| *date)?
            .into_iter()
            .map(|(date, (released, source))| {
                (
                    REPORTS.to_owned(),
                    date,
                    // The record itself is no value of a market: readable as its report's
                    // day says, by the reader of the reports.
                    instant(released),
                    vec![
                        Some(FieldValue::Integer(i64::from(released.0))),
                        Some(FieldValue::Text(source)),
                    ],
                )
            })
            .collect(),
    });
    Ok(sides)
}

/// Whether what `view`'s relations hold equals what the files of `data_root` tell, per
/// series: the same value in memory, as a reader holds it.
fn equal(view: &View, data_root: &Path) -> Result<Vec<(BuiltinSeries, bool)>> {
    let read = |series: BuiltinSeries| view.declared(series.relation());
    let io = |series: BuiltinSeries| move |error: io::Error| file_error(series, &error);
    let rates = PolicyRates::open(data_root).map_err(io(BuiltinSeries::PolicyRate))?;
    let reference = FxReference::open(data_root).map_err(io(BuiltinSeries::FxReference))?;
    let reports = Cot::open(data_root).map_err(io(BuiltinSeries::Cot))?;
    let same_cot = cot(read(BuiltinSeries::Cot), read(BuiltinSeries::CotReleased))
        .is_ok_and(|held| held == reports);
    Ok(vec![
        (
            BuiltinSeries::PolicyRate,
            read(BuiltinSeries::PolicyRate)
                .map(policy_rates)
                .transpose()
                .is_ok_and(|held| held.unwrap_or_default() == rates),
        ),
        (
            BuiltinSeries::FxReference,
            read(BuiltinSeries::FxReference)
                .map(fx_reference)
                .transpose()
                .is_ok_and(|held| held.unwrap_or_default() == reference),
        ),
        (BuiltinSeries::Cot, same_cot),
        (BuiltinSeries::CotReleased, same_cot),
    ])
}

/// Adds to the relations the rows the files of `data_root` tell and they do not hold, in one
/// publish, reads them back, and records the files whose relation tells the same: those are
/// read from the relation from now on. `dry_run` only says what would be added. Run while
/// no import writes the files.
///
/// Nothing is removed and no file is changed. A relation that holds a row its file does not
/// tell is an error, and nothing is published.
pub fn sync(
    plane: &DataPlane,
    data_root: &Path,
    fetched_at: i64,
    dry_run: bool,
) -> Result<Vec<SeriesSynced>> {
    let view = plane.open_view()?;
    let sides = sides(&view, data_root)?;
    let before = recorded(data_root);
    let was_read = |series: BuiltinSeries| {
        view.declared(series.relation()).is_some()
            && matches!(
                (before.get(series.file()), series.told(data_root)),
                (Some(recorded), Ok(told)) if recorded.is(&told)
            )
    };
    if dry_run {
        return Ok(sides
            .iter()
            .map(|side| SeriesSynced {
                series: side.series,
                file_rows: side.file_rows,
                held: side.held,
                added: side.missing.len(),
                read: was_read(side.series),
            })
            .collect());
    }
    // The files are read before the rows are compared again below: a file an import wrote
    // in between is not the one recorded when a view next reads it.
    let mut files = BTreeMap::new();
    for side in &sides {
        let told = side
            .series
            .told(data_root)
            .map_err(|error| file_error(side.series, &error))?;
        files.insert(side.series.file().to_owned(), told);
    }
    let mut ingest = plane.ingest()?;
    let mut staged = false;
    for side in &sides {
        if side.missing.is_empty() {
            continue;
        }
        let batch = view
            .declared(side.series.relation())
            .into_iter()
            .flat_map(|declared| declared.all())
            .flat_map(|chunk| (0..chunk.len()).map(move |i| chunk.batch(i)))
            .max()
            .map_or(1, |batch| batch + 1);
        let stamp = Stamp { fetched_at, batch };
        let rows: Vec<DeclaredRow> = side
            .missing
            .iter()
            .map(|(entity, date, usable_from, fields)| {
                stamp.row(entity, *date, *usable_from, fields.clone())
            })
            .collect();
        let given = rows.len();
        let added = ingest.add_declared(&side.declaration, rows)?.added;
        if added != given {
            return Err(corrupt(format!(
                "{}: {} of {given} rows of series/{} would not be kept",
                side.series.relation(),
                given - added,
                side.series.file()
            )));
        }
        staged = true;
    }
    let after = if staged {
        match ingest.publish()? {
            Publication::Unchanged | Publication::Published { .. } => plane.open_view()?,
        }
    } else {
        view
    };
    let equal = equal(&after, data_root)?;
    let mut now = before;
    for (series, same) in &equal {
        // The record of the days has no relation while its file tells of no day.
        let held = after.declared(series.relation()).is_some()
            || (*series == BuiltinSeries::CotReleased && files[series.file()].length == 0);
        if *same && held {
            now.insert(
                series.file().to_owned(),
                Recorded::Told(files[series.file()].clone()),
            );
        } else {
            now.remove(series.file());
        }
    }
    record(data_root, &now).map_err(Error::Io)?;
    Ok(sides
        .iter()
        .map(|side| SeriesSynced {
            series: side.series,
            file_rows: side.file_rows,
            held: side.held,
            added: side.missing.len(),
            read: now.contains_key(side.series.file()),
        })
        .collect())
}

/// Has the views read every file itself again: forgets the files recorded. The relations
/// stay as they are and are not read.
pub fn read_files(data_root: &Path) -> io::Result<()> {
    match std::fs::metadata(data_root.join("series").join(SYNCED_FILE)) {
        Ok(_) => record(data_root, &BTreeMap::new()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Whether the relations of `data_root` are kept up with its series files: some file is
/// recorded ([`sync`] found a relation to tell the same and nothing has had the
/// files read again since, [`read_files`]). An import follows its file with [`sync`] only
/// then, so that a data root set back to its files stays so until a person moves it again.
pub fn followed(data_root: &Path) -> bool {
    !recorded(data_root).is_empty()
}

/// Which files' relations a view of `data_root` reads now.
pub fn read_from_relations(view: &View, data_root: &Path) -> Vec<BuiltinSeries> {
    BuiltinSeries::ALL
        .into_iter()
        .filter(|series| {
            view.declared(series.relation()).is_some() && told_the_same(data_root, &[*series])
        })
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
fn sha256_of(bytes: &[u8]) -> io::Result<[u8; 32]> {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    Ok(digest.as_ref().try_into().expect("SHA-256 is 32 bytes"))
}

/// A browser has no data root, so there is no series file to tell about there.
#[cfg(target_arch = "wasm32")]
fn sha256_of(_bytes: &[u8]) -> io::Result<[u8; 32]> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    fn rate(date: &str, percent: Option<f64>, known: &str) -> RateRow {
        RateRow {
            date: day(date),
            percent,
            known: day(known),
        }
    }

    fn reference(date: &str, known: &str, per_eur: &[Option<f64>]) -> ReferenceRow {
        ReferenceRow {
            date: day(date),
            known: day(known),
            per_eur: per_eur.to_vec(),
        }
    }

    fn report(date: &str, market: &'static str, known: &str, first: Option<f64>) -> CotRow {
        let mut values: CotValues = [None; COT_COLUMNS.len()];
        values[0] = first;
        values[3] = Some(7.0);
        CotRow {
            date: day(date),
            market,
            known: day(known),
            values,
        }
    }

    fn released(days: &[(&str, &str)]) -> CotReleased {
        CotReleased::from_days(
            days.iter()
                .map(|(date, out)| (day(date), (day(out), "observed".to_owned())))
                .collect(),
        )
    }

    /// What a view of `root` reads, and which files it reads from their relations.
    fn read(root: &Path) -> (PolicyRates, FxReference, Cot, Vec<BuiltinSeries>) {
        let view = DataPlane::new(root).open_view().unwrap();
        (
            view.policy_rates().unwrap().as_ref().clone(),
            view.fx_reference().unwrap().as_ref().clone(),
            view.cot().unwrap().as_ref().clone(),
            read_from_relations(&view, root),
        )
    }

    fn files(root: &Path) -> (PolicyRates, FxReference, Cot) {
        (
            PolicyRates::open(root).unwrap(),
            FxReference::open(root).unwrap(),
            Cot::open(root).unwrap(),
        )
    }

    fn added(synced: &[SeriesSynced]) -> Vec<usize> {
        synced.iter().map(|series| series.added).collect()
    }

    #[test]
    fn a_view_reads_the_relations_only_while_they_tell_what_the_files_tell() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let plane = DataPlane::new(root);
        let rates = vec![
            ("USD", rate("2024-01-10", Some(5.5), "2024-01-11")),
            ("USD", rate("2024-03-20", Some(5.25), "2024-03-21")),
            // No policy rate from a day on, and a rate told again differently later.
            ("JPY", rate("2024-01-10", None, "2024-01-11")),
            ("JPY", rate("2024-03-19", Some(0.1), "2024-03-20")),
            ("JPY", rate("2024-03-19", Some(0.25), "2024-04-02")),
        ];
        PolicyRates::from_rows(rates.clone()).write(root).unwrap();
        let currencies = vec!["USD".to_owned(), "JPY".to_owned()];
        let references = vec![
            reference("2024-01-10", "2024-01-11", &[Some(1.1), Some(160.0)]),
            reference("2024-01-11", "2024-01-12", &[Some(1.2), None]),
            reference("2024-01-11", "2024-01-15", &[Some(1.2), Some(161.0)]),
        ];
        FxReference::from_rows(currencies.clone(), references.clone())
            .write(root)
            .unwrap();
        let reports = vec![
            report("2024-01-09", "JPY", "2024-01-16", Some(1000.0)),
            report("2024-01-09", "EUR", "2024-01-16", Some(2000.0)),
            report("2024-01-09", "JPY", "2024-02-01", Some(1001.0)),
            // A report whose day of coming out is not recorded: kept, not read.
            report("2024-01-16", "JPY", "2024-01-23", Some(1100.0)),
        ];
        Cot::from_rows(reports.clone()).write(root).unwrap();
        released(&[("2024-01-09", "2024-01-12")])
            .write(root)
            .unwrap();

        // Before: the files are read; a dry run says what would be added and adds nothing.
        let expected = files(root);
        assert_eq!(expected.2.unreleased(), vec![day("2024-01-16")]);
        let dry = sync(&plane, root, 1, true).unwrap();
        assert_eq!(added(&dry), vec![5, 3, 4, 1]);
        assert!(dry.iter().all(|series| !series.read && series.held == 0));
        let (rates_read, reference_read, cot_read, from) = read(root);
        assert_eq!(
            (&rates_read, &reference_read, &cot_read),
            (&expected.0, &expected.1, &expected.2)
        );
        assert!(from.is_empty());

        // Moved: the relations are read and tell the same; again adds nothing.
        let moved = sync(&plane, root, 1, false).unwrap();
        assert_eq!(added(&moved), vec![5, 3, 4, 1]);
        assert!(moved.iter().all(|series| series.read));
        let (rates_read, reference_read, cot_read, from) = read(root);
        assert_eq!(
            (&rates_read, &reference_read, &cot_read),
            (&expected.0, &expected.1, &expected.2)
        );
        assert_eq!(from, BuiltinSeries::ALL);
        let again = sync(&plane, root, 2, false).unwrap();
        assert_eq!(added(&again), vec![0, 0, 0, 0]);
        assert!(again.iter().all(|series| series.read));
        assert_eq!(
            again.iter().map(|series| series.held).collect::<Vec<_>>(),
            vec![5, 3, 4, 1]
        );

        // An import adds to the files (a currency's column among them, and the day a held
        // report came out on): the files are read until the next sync.
        let mut more_rates = rates.clone();
        more_rates.push(("USD", rate("2024-06-12", Some(5.0), "2024-06-13")));
        PolicyRates::from_rows(more_rates).write(root).unwrap();
        let mut wider: Vec<ReferenceRow> = references
            .iter()
            .map(|row| {
                let mut row = row.clone();
                row.per_eur.push(None);
                row
            })
            .collect();
        wider.push(reference(
            "2024-01-12",
            "2024-01-13",
            &[Some(1.3), Some(162.0), Some(0.85)],
        ));
        let mut wider_currencies = currencies.clone();
        wider_currencies.push("GBP".to_owned());
        FxReference::from_rows(wider_currencies, wider)
            .write(root)
            .unwrap();
        released(&[("2024-01-09", "2024-01-12"), ("2024-01-16", "2024-01-19")])
            .write(root)
            .unwrap();
        let expected = files(root);
        assert!(expected.2.unreleased().is_empty());
        let (rates_read, reference_read, cot_read, from) = read(root);
        assert_eq!(
            (&rates_read, &reference_read, &cot_read),
            (&expected.0, &expected.1, &expected.2)
        );
        assert_eq!(from, vec![BuiltinSeries::Cot]);
        let more = sync(&plane, root, 3, false).unwrap();
        assert_eq!(added(&more), vec![1, 1, 0, 1]);
        let (rates_read, reference_read, cot_read, from) = read(root);
        assert_eq!(
            (&rates_read, &reference_read, &cot_read),
            (&expected.0, &expected.1, &expected.2)
        );
        assert_eq!(from, BuiltinSeries::ALL);

        // Back to the files: nothing is removed, and the relations are not read.
        read_files(root).unwrap();
        let (rates_read, _, _, from) = read(root);
        assert_eq!(rates_read, expected.0);
        assert!(from.is_empty());
        assert!(
            sync(&plane, root, 4, false)
                .unwrap()
                .iter()
                .all(|series| series.read)
        );

        // A file that tells less than its relation holds: nothing is added, and the file
        // is what a view reads.
        PolicyRates::from_rows(rates).write(root).unwrap();
        assert!(matches!(
            sync(&plane, root, 5, false),
            Err(Error::Corrupt(_))
        ));
        let (rates_read, _, _, from) = read(root);
        assert_eq!(rates_read, PolicyRates::open(root).unwrap());
        assert!(!from.contains(&BuiltinSeries::PolicyRate));
    }

    /// A file put back with other bytes of the same length is not the file recorded: a view
    /// reads the file. And a record of the form before (the length alone) is followed, with
    /// every file read itself until the next sync records it.
    #[test]
    fn a_file_of_the_same_length_and_other_bytes_is_read_itself() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let plane = DataPlane::new(root);
        let rates = |percent: f64| {
            PolicyRates::from_rows(vec![(
                "USD",
                rate("2024-01-10", Some(percent), "2024-01-11"),
            )])
        };
        rates(5.5).write(root).unwrap();
        sync(&plane, root, 1, false).unwrap();
        assert!(read(root).3.contains(&BuiltinSeries::PolicyRate));

        let path = BuiltinSeries::PolicyRate.path(root);
        let length = std::fs::metadata(&path).unwrap().len();
        rates(6.5).write(root).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), length);
        let (read_now, _, _, from) = read(root);
        assert_eq!(read_now, rates(6.5));
        assert!(!from.contains(&BuiltinSeries::PolicyRate));
        // The file recorded, put back, is read from its relation again.
        rates(5.5).write(root).unwrap();
        let (read_now, _, _, from) = read(root);
        assert_eq!(read_now, rates(5.5));
        assert!(from.contains(&BuiltinSeries::PolicyRate));

        // The record as it was written before: the lengths alone.
        let record = root.join("series").join(SYNCED_FILE);
        let before: BTreeMap<String, serde_json::Value> =
            serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
        let lengths: BTreeMap<&String, &serde_json::Value> = before
            .iter()
            .map(|(file, told)| (file, &told["length"]))
            .collect();
        std::fs::write(&record, serde_json::to_vec(&lengths).unwrap()).unwrap();
        assert!(followed(root));
        assert!(read(root).3.is_empty());
        let synced = sync(&plane, root, 2, false).unwrap();
        assert!(
            synced
                .iter()
                .any(|series| series.series == BuiltinSeries::PolicyRate && series.read)
        );
        assert_eq!(
            serde_json::from_slice::<BTreeMap<String, serde_json::Value>>(
                &std::fs::read(&record).unwrap()
            )
            .unwrap(),
            before
        );
        assert!(read(root).3.contains(&BuiltinSeries::PolicyRate));
    }

    #[test]
    fn a_data_root_without_the_files_has_nothing_to_move() {
        let dir = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(dir.path());
        let synced = sync(&plane, dir.path(), 1, false).unwrap();
        assert_eq!(added(&synced), vec![0, 0, 0, 0]);
        let (rates, reference, cot, from) = read(dir.path());
        assert_eq!((rates, reference, cot), files(dir.path()));
        assert!(from.is_empty());
    }
}
