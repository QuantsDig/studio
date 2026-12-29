//! Relations a provider declares (docs/spec/data.md §4.23): data that belongs to no relation
//! this build knows by name, kept in the Data Plane with the columns its declaration tells
//! (docs/spec/provider.md §3.4). A row is one observation: what it is of (`entity`), the time
//! it is about (`period`), its values, when the source says it published it, when this
//! machine received it, and from when a decision may read it (`usable_from`, decided by the
//! caller that ingests; a row without it is held and read by nothing).
//!
//! Rows are only added. A value the source states again for the same entity and period is a
//! new row; a row whose values equal the latest stored row of its entity and period is not
//! added. Segments are one per UTC calendar month of the row's time (`usable_from`, or
//! `fetched_at` for a held row), in `(entity, time, period, batch)` order, so the rows of one
//! entity are one contiguous range of every column of a segment, in the order they became
//! readable.
//!
//! The view's manifest names the relation `<provider>.<dataset>.v<schema_version>` and keeps
//! the declaration as a file of its own, under the name of the relation followed by
//! [`DECLARATION_SUFFIX`]: a build that does not know these names hands both entries on to
//! the next view and keeps their files (the manifest names its relations; see
//! `store::FORMAT`).

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use arrow_array::cast::AsArray;
use arrow_array::types::{
    Date32Type, Float64Type, Int64Type, TimestampMicrosecondType, UInt64Type,
};
use arrow_array::{
    Array, ArrayRef, BooleanArray, Date32Array, Float64Array, Int64Array, RecordBatch, StringArray,
    TimestampMicrosecondArray, UInt64Array,
};
use arrow_schema::{DataType, Field, Schema, SchemaRef, TimeUnit};
use serde::{Deserialize, Serialize};

use crate::date::Date;
use crate::error::{Error, Rejection, Result};
use crate::relation::NullableF64;
use crate::store::{Segment, SegmentMeta, map_file};

/// What follows a declared relation's name in the manifest entry that holds its declaration.
pub(crate) const DECLARATION_SUFFIX: &str = "#declaration";

const DAY_MICROS: i64 = 86_400_000_000;

const ENTITY: usize = 0;
const USABLE_FROM: usize = 1;
const PERIOD: usize = 2;
const PERIOD_END: usize = 3;
const PUBLISHED_AT: usize = 4;
const FETCHED_AT: usize = 5;
const BATCH: usize = 6;
const FIRST_FIELD: usize = 7;

/// The columns every declared relation has, before its declared fields.
const FIXED_COLUMNS: [&str; FIRST_FIELD] = [
    "entity",
    "usable_from",
    "period",
    "period_end",
    "published_at",
    "fetched_at",
    "batch",
];

/// Whether a row's period is a day or an instant.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PeriodKind {
    /// Days since 1970-01-01.
    Date,
    /// UTC microseconds since 1970-01-01.
    Time,
}

/// From when a published value may be read (`publication.availability`). The rows hold the
/// instant itself in `usable_from`; a reader applies this with its own market's clock.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    /// From the day after `usable_from`.
    #[default]
    NextDay,
    /// From `usable_from` itself.
    Instant,
}

/// The type of a declared field.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum FieldKind {
    #[serde(rename = "decimal")]
    Decimal,
    #[serde(rename = "integer")]
    Integer,
    #[serde(rename = "string")]
    Text,
    #[serde(rename = "boolean")]
    Flag,
}

/// One declared field: a value column.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct DeclaredField {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: FieldKind,
    /// The unit the provider declared, as it wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

/// What a declared relation holds, as the Data Plane keeps it beside the rows.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Declaration {
    pub provider: String,
    pub dataset: String,
    pub schema_version: u32,
    /// The kind of thing an entity names (`instrument`, `fx_pair`, `market`, `custom`, …), as
    /// the provider declared it. The rows hold the entity as the provider wrote it.
    pub entity: String,
    pub period: PeriodKind,
    pub fields: Vec<DeclaredField>,
    /// What a reader does with `usable_from`.
    #[serde(default)]
    pub availability: Availability,
    /// Whether the segments are written sealed ([`crate::sealed`]).
    #[serde(default)]
    pub sealed: bool,
}

fn named(text: &str, extra: &[char]) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || extra.contains(&c))
}

impl Declaration {
    /// The relation's name in the manifest.
    pub fn relation(&self) -> String {
        format!(
            "{}.{}.v{}",
            self.provider, self.dataset, self.schema_version
        )
    }

    /// Whether the names can be a relation's and the fields are columns of their own.
    pub fn check(&self) -> Result<(), Rejection> {
        let dataset = named(&self.dataset, &['.', '_'])
            && !self.dataset.starts_with('.')
            && !self.dataset.ends_with('.');
        let mut seen = HashSet::new();
        let fields = !self.fields.is_empty()
            && self.fields.iter().all(|field| {
                named(&field.name, &['_'])
                    && !FIXED_COLUMNS.contains(&field.name.as_str())
                    && seen.insert(field.name.as_str())
            });
        if named(&self.provider, &['_', '-'])
            && dataset
            && self.schema_version >= 1
            && !self.entity.is_empty()
            && fields
        {
            Ok(())
        } else {
            Err(Rejection::DeclaredInvalidDeclaration)
        }
    }

    /// Whether rows stored under `stored` stay as they are under this declaration: the same
    /// keys, and the stored fields first, unchanged (fields are only added at the end).
    fn extends(&self, stored: &Declaration) -> bool {
        self.relation() == stored.relation()
            && self.entity == stored.entity
            && self.period == stored.period
            && self.availability == stored.availability
            && self.fields.len() >= stored.fields.len()
            && self.fields[..stored.fields.len()] == stored.fields[..]
    }

    fn period_type(&self) -> DataType {
        match self.period {
            PeriodKind::Date => DataType::Date32,
            PeriodKind::Time => instant(),
        }
    }

    pub(crate) fn schema(&self) -> SchemaRef {
        let mut fields = vec![
            Field::new(FIXED_COLUMNS[ENTITY], DataType::Utf8, false),
            Field::new(FIXED_COLUMNS[USABLE_FROM], instant(), true),
            Field::new(FIXED_COLUMNS[PERIOD], self.period_type(), false),
            Field::new(FIXED_COLUMNS[PERIOD_END], self.period_type(), true),
            Field::new(FIXED_COLUMNS[PUBLISHED_AT], instant(), true),
            Field::new(FIXED_COLUMNS[FETCHED_AT], instant(), false),
            Field::new(FIXED_COLUMNS[BATCH], DataType::UInt64, false),
        ];
        fields.extend(self.fields.iter().map(|field| {
            let kind = match field.kind {
                FieldKind::Decimal => DataType::Float64,
                FieldKind::Integer => DataType::Int64,
                FieldKind::Text => DataType::Utf8,
                FieldKind::Flag => DataType::Boolean,
            };
            Field::new(&field.name, kind, true)
        }));
        Arc::new(Schema::new(fields))
    }
}

fn instant() -> DataType {
    DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into()))
}

/// One value of a declared field.
#[derive(Clone, PartialEq, Debug)]
pub enum FieldValue {
    Decimal(f64),
    Integer(i64),
    Text(String),
    Flag(bool),
}

/// One observation.
#[derive(Clone, PartialEq, Debug)]
pub struct DeclaredRow {
    pub entity: String,
    /// Days or UTC microseconds since 1970-01-01, by the declaration's [`PeriodKind`].
    pub period: i64,
    pub period_end: Option<i64>,
    /// When the source says it published the row (UTC microseconds).
    pub published_at: Option<i64>,
    /// When this machine first received the row (UTC microseconds).
    pub fetched_at: i64,
    /// The ingestion that brought the row.
    pub batch: u64,
    /// From when a decision may read the row (UTC microseconds); `None` holds the row.
    pub usable_from: Option<i64>,
    /// The declared fields in order; `None` where the source stated no value.
    pub fields: Vec<Option<FieldValue>>,
}

impl DeclaredRow {
    /// The time by which the row is placed: when it became readable, or for a held row when
    /// it was received.
    fn time(&self) -> i64 {
        self.usable_from.unwrap_or(self.fetched_at)
    }

    fn day(&self) -> i32 {
        self.time().div_euclid(DAY_MICROS) as i32
    }

    pub(crate) fn month(&self) -> i32 {
        Date(self.day()).month()
    }

    fn fits(&self, declaration: &Declaration) -> bool {
        let day =
            |value: i64| declaration.period == PeriodKind::Time || i32::try_from(value).is_ok();
        !self.entity.is_empty()
            && day(self.period)
            && self
                .period_end
                .is_none_or(|end| end >= self.period && day(end))
            && self.fields.len() == declaration.fields.len()
            && self
                .fields
                .iter()
                .zip(&declaration.fields)
                .all(|(value, field)| match (value, field.kind) {
                    (None, _)
                    | (Some(FieldValue::Integer(_)), FieldKind::Integer)
                    | (Some(FieldValue::Text(_)), FieldKind::Text)
                    | (Some(FieldValue::Flag(_)), FieldKind::Flag) => true,
                    (Some(FieldValue::Decimal(value)), FieldKind::Decimal) => value.is_finite(),
                    _ => false,
                })
    }

    /// What tells a row stated again from the row it states again: the values and the end
    /// of the period.
    fn states(&self) -> (Option<i64>, &[Option<FieldValue>]) {
        (self.period_end, &self.fields)
    }
}

pub(crate) fn sort(rows: &mut [DeclaredRow]) {
    rows.sort_by(|a, b| {
        (a.entity.as_str(), a.time(), a.period, a.batch).cmp(&(
            b.entity.as_str(),
            b.time(),
            b.period,
            b.batch,
        ))
    });
}

/// The rows (in the order of [`sort`]) as one segment.
pub(crate) fn to_batch(declaration: &Declaration, rows: &[DeclaredRow]) -> Result<RecordBatch> {
    let instants = |values: Vec<Option<i64>>| -> ArrayRef {
        Arc::new(TimestampMicrosecondArray::from(values).with_timezone("UTC"))
    };
    let periods = |values: Vec<Option<i64>>| -> ArrayRef {
        match declaration.period {
            PeriodKind::Date => Arc::new(Date32Array::from(
                values
                    .into_iter()
                    .map(|value| value.map(|day| day as i32))
                    .collect::<Vec<_>>(),
            )),
            PeriodKind::Time => instants(values),
        }
    };
    let mut columns: Vec<ArrayRef> = vec![
        Arc::new(StringArray::from_iter_values(
            rows.iter().map(|row| row.entity.as_str()),
        )),
        instants(rows.iter().map(|row| row.usable_from).collect()),
        periods(rows.iter().map(|row| Some(row.period)).collect()),
        periods(rows.iter().map(|row| row.period_end).collect()),
        instants(rows.iter().map(|row| row.published_at).collect()),
        instants(rows.iter().map(|row| Some(row.fetched_at)).collect()),
        Arc::new(UInt64Array::from_iter_values(
            rows.iter().map(|row| row.batch),
        )),
    ];
    for (k, field) in declaration.fields.iter().enumerate() {
        let values = rows
            .iter()
            .map(|row| row.fields.get(k).and_then(Option::as_ref));
        columns.push(match field.kind {
            FieldKind::Decimal => Arc::new(Float64Array::from_iter(values.map(|v| match v {
                Some(FieldValue::Decimal(value)) => Some(*value),
                _ => None,
            }))),
            FieldKind::Integer => Arc::new(Int64Array::from_iter(values.map(|v| match v {
                Some(FieldValue::Integer(value)) => Some(*value),
                _ => None,
            }))),
            FieldKind::Text => Arc::new(StringArray::from_iter(values.map(|v| match v {
                Some(FieldValue::Text(value)) => Some(value.as_str()),
                _ => None,
            }))),
            FieldKind::Flag => Arc::new(BooleanArray::from(
                values
                    .map(|v| match v {
                        Some(FieldValue::Flag(value)) => Some(*value),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
            )),
        });
    }
    Ok(RecordBatch::try_new(declaration.schema(), columns)?)
}

/// The first and last UTC day of the rows' times (see [`DeclaredRow::time`]).
pub(crate) fn days(rows: &[DeclaredRow]) -> Option<(Date, Date)> {
    let days = rows.iter().map(DeclaredRow::day);
    Some((Date(days.clone().min()?), Date(days.max()?)))
}

/// One declared relation as a reader mapped it.
pub(crate) struct DeclaredSegments {
    pub declaration: Declaration,
    pub metas: Vec<SegmentMeta>,
    pub batches: Vec<Segment>,
}

impl DeclaredSegments {
    pub(crate) fn map(
        files: &Path,
        declaration: Declaration,
        metas: &[SegmentMeta],
    ) -> Result<DeclaredSegments> {
        let schema = declaration.schema();
        let mut batches = Vec::with_capacity(metas.len());
        for meta in metas {
            let batch = map_file(&files.join(&meta.file), &schema)?;
            if batch.num_rows() != meta.rows {
                return Err(Error::Corrupt(format!("{} row count", meta.file)));
            }
            batches.push(batch);
        }
        Ok(DeclaredSegments {
            declaration,
            metas: metas.to_vec(),
            batches,
        })
    }

    /// The declaration kept in a view's files; `None` when this build cannot read it (a
    /// later build wrote a kind it does not know): the relation is then one this build
    /// hands on unread.
    pub(crate) fn declaration(bytes: &[u8]) -> Option<Declaration> {
        let declaration: Declaration = serde_json::from_slice(bytes).ok()?;
        declaration.check().ok()?;
        Some(declaration)
    }
}

/// What a declared relation holds in a view ([`Declared::receipt`]).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DeclaredReceipt {
    pub rows: usize,
    /// UTC microseconds of the latest receipt of a row; `None` for no row.
    pub last_fetched_at: Option<i64>,
    pub last_batch: u64,
    /// The files that hold the rows, with their row counts, in the order they were written.
    pub files: Vec<(String, usize)>,
}

/// A declared relation of a view.
#[derive(Clone, Copy)]
pub struct Declared<'v> {
    pub(crate) segments: &'v DeclaredSegments,
}

impl<'v> Declared<'v> {
    pub fn declaration(&self) -> &'v Declaration {
        &self.segments.declaration
    }

    /// How many rows the relation holds, held rows and rows stated again included.
    pub fn rows(&self) -> usize {
        self.segments.metas.iter().map(|meta| meta.rows).sum()
    }

    /// What the relation holds in this view, for a record of what a computation read: the
    /// number of rows, the latest time a row was received and the last receipt number, and
    /// the files that hold them. The files are written once and never changed, and a relation
    /// is added to, so the list tells exactly which rows there were.
    pub fn receipt(&self) -> DeclaredReceipt {
        let mut last_fetched_at: Option<i64> = None;
        let mut last_batch = 0;
        for chunk in self.all() {
            for i in 0..chunk.len() {
                last_fetched_at = last_fetched_at.max(Some(chunk.fetched_at(i)));
                last_batch = last_batch.max(chunk.batch(i));
            }
        }
        DeclaredReceipt {
            rows: self.rows(),
            last_fetched_at,
            last_batch,
            files: self
                .segments
                .metas
                .iter()
                .map(|meta| (meta.file.clone(), meta.rows))
                .collect(),
        }
    }

    /// The first and last UTC day on which a row became readable (or, held, was received).
    pub fn span(&self) -> Option<(Date, Date)> {
        let metas = &self.segments.metas;
        Some((
            metas.iter().map(|meta| meta.min_date).min()?,
            metas.iter().map(|meta| meta.max_date).max()?,
        ))
    }

    fn chunk(&self, segment: &'v Segment, rows: Range<usize>) -> DeclaredChunk<'v> {
        DeclaredChunk {
            segment,
            period: self.segments.declaration.period,
            start: rows.start,
            len: rows.len(),
        }
    }

    /// The rows of one entity, in the order they became readable: one chunk per segment
    /// that has any. Column data is not copied.
    pub fn entity(&self, entity: &str) -> Vec<DeclaredChunk<'v>> {
        self.segments
            .batches
            .iter()
            .filter_map(|segment| {
                let names = segment.column(ENTITY).as_string::<i32>();
                let rows = run(names, entity);
                (!rows.is_empty()).then(|| self.chunk(segment, rows))
            })
            .collect()
    }

    /// Every row, one chunk per segment, each in `(entity, time)` order.
    pub fn all(&self) -> Vec<DeclaredChunk<'v>> {
        self.segments
            .batches
            .iter()
            .map(|segment| self.chunk(segment, 0..segment.num_rows()))
            .collect()
    }
}

/// The rows of `entity` in a segment's entity column (sorted).
fn run(names: &StringArray, entity: &str) -> Range<usize> {
    let search = |below: &dyn Fn(&str) -> bool| {
        let (mut lo, mut hi) = (0, names.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if below(names.value(mid)) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    };
    search(&|name| name < entity)..search(&|name| name <= entity)
}

/// Rows of one segment of a declared relation; column data is not copied. Rows are indexed
/// from the chunk's first.
#[derive(Clone, Copy)]
pub struct DeclaredChunk<'v> {
    segment: &'v Segment,
    period: PeriodKind,
    start: usize,
    len: usize,
}

impl<'v> DeclaredChunk<'v> {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn instant(&self, column: usize, i: usize) -> Option<i64> {
        let values = self
            .segment
            .column(column)
            .as_primitive::<TimestampMicrosecondType>();
        values
            .is_valid(self.start + i)
            .then(|| values.value(self.start + i))
    }

    fn period_at(&self, column: usize, i: usize) -> Option<i64> {
        match self.period {
            PeriodKind::Time => self.instant(column, i),
            PeriodKind::Date => {
                let values = self.segment.column(column).as_primitive::<Date32Type>();
                values
                    .is_valid(self.start + i)
                    .then(|| i64::from(values.value(self.start + i)))
            }
        }
    }

    pub fn entity(&self, i: usize) -> &'v str {
        self.segment
            .column(ENTITY)
            .as_string::<i32>()
            .value(self.start + i)
    }

    /// From when a decision may read row `i`; `None` for a held row.
    pub fn usable_from(&self, i: usize) -> Option<i64> {
        self.instant(USABLE_FROM, i)
    }

    pub fn period(&self, i: usize) -> i64 {
        self.period_at(PERIOD, i).unwrap_or_default()
    }

    pub fn period_end(&self, i: usize) -> Option<i64> {
        self.period_at(PERIOD_END, i)
    }

    pub fn published_at(&self, i: usize) -> Option<i64> {
        self.instant(PUBLISHED_AT, i)
    }

    pub fn fetched_at(&self, i: usize) -> i64 {
        self.instant(FETCHED_AT, i).unwrap_or_default()
    }

    pub fn batch(&self, i: usize) -> u64 {
        self.segment
            .column(BATCH)
            .as_primitive::<UInt64Type>()
            .value(self.start + i)
    }

    /// The decimal field at position `field` of the declaration, as a column of this chunk.
    /// Panics when that field is not a decimal.
    pub fn decimals(&self, field: usize) -> NullableF64<'v> {
        NullableF64::of(
            self.segment
                .column(FIRST_FIELD + field)
                .as_primitive::<Float64Type>(),
            self.start,
        )
    }

    /// The value of the field at position `field` of the declaration in row `i`.
    pub fn value(&self, field: usize, i: usize) -> Option<FieldValue> {
        let column = self.segment.column(FIRST_FIELD + field);
        let at = self.start + i;
        if !column.is_valid(at) {
            return None;
        }
        Some(match column.data_type() {
            DataType::Float64 => {
                FieldValue::Decimal(column.as_primitive::<Float64Type>().value(at))
            }
            DataType::Int64 => FieldValue::Integer(column.as_primitive::<Int64Type>().value(at)),
            DataType::Utf8 => FieldValue::Text(column.as_string::<i32>().value(at).to_owned()),
            _ => FieldValue::Flag(column.as_boolean().value(at)),
        })
    }

    /// Row `i` with `width` fields: the fields the segment was written with, then none.
    fn row(&self, i: usize, stored: usize, width: usize) -> DeclaredRow {
        DeclaredRow {
            entity: self.entity(i).to_owned(),
            period: self.period(i),
            period_end: self.period_end(i),
            published_at: self.published_at(i),
            fetched_at: self.fetched_at(i),
            batch: self.batch(i),
            usable_from: self.usable_from(i),
            fields: (0..width)
                .map(|field| (field < stored).then(|| self.value(field, i)).flatten())
                .collect(),
        }
    }
}

impl Declared<'_> {
    /// Every row of segment `s` under a declaration of `width` fields.
    pub(crate) fn segment_rows(&self, s: usize, width: usize) -> Vec<DeclaredRow> {
        let segment = &self.segments.batches[s];
        let chunk = self.chunk(segment, 0..segment.num_rows());
        let stored = self.segments.declaration.fields.len();
        (0..chunk.len())
            .map(|i| chunk.row(i, stored, width))
            .collect()
    }
}

/// What staging rows of a declared relation did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DeclaredStaged {
    /// Rows the publish will add.
    pub added: usize,
    /// Rows left out: their values are those of the latest row of their entity and period.
    pub same: usize,
}

/// Checks `rows` against `declaration` and the relation as stored, and leaves the rows a
/// publish adds: those whose values differ from the latest row of their entity and period
/// (stored, or earlier among `rows`).
pub(crate) fn stage(
    declaration: &Declaration,
    stored: Option<Declared<'_>>,
    rows: Vec<DeclaredRow>,
) -> Result<(Vec<DeclaredRow>, DeclaredStaged), Rejection> {
    declaration.check()?;
    if stored.is_some_and(|stored| !declaration.extends(stored.declaration())) {
        return Err(Rejection::DeclaredSchemaChanged);
    }
    if rows.iter().any(|row| !row.fits(declaration)) {
        return Err(Rejection::DeclaredInvalidRow);
    }
    let width = declaration.fields.len();
    // The entities the rows name, numbered, and the periods named of each.
    let mut entities: HashMap<&str, u32> = HashMap::new();
    let mut wanted: Vec<HashSet<i64>> = Vec::new();
    for row in &rows {
        let next = entities.len() as u32;
        let entity = *entities.entry(&row.entity).or_insert(next);
        if entity == next {
            wanted.push(HashSet::new());
        }
        wanted[entity as usize].insert(row.period);
    }
    // What is already told of each of those entities and periods, in the order it was
    // received: the stored rows, then the staged rows as they are added.
    enum Told {
        Stored(DeclaredRow),
        Added(usize),
    }
    /// The instant each is read from (none for a held one), with the row.
    type Statements = Vec<(Option<i64>, Told)>;
    let mut told: HashMap<(u32, i64), Statements> = HashMap::new();
    if let Some(stored) = stored {
        let fields = stored.declaration().fields.len();
        for (name, entity) in &entities {
            let periods = &wanted[*entity as usize];
            for chunk in stored.entity(name) {
                for i in 0..chunk.len() {
                    let period = chunk.period(i);
                    if periods.contains(&period) {
                        told.entry((*entity, period)).or_default().push((
                            chunk.usable_from(i),
                            Told::Stored(chunk.row(i, fields, width)),
                        ));
                    }
                }
            }
        }
        for rows in told.values_mut() {
            rows.sort_by_key(|(_, row)| match row {
                Told::Stored(row) => (row.batch, row.fetched_at),
                Told::Added(_) => (u64::MAX, i64::MAX),
            });
        }
    }
    drop(wanted);
    let total = rows.len();
    let mut added: Vec<DeclaredRow> = Vec::new();
    let keys: Vec<(u32, i64)> = rows
        .iter()
        .map(|row| (entities[row.entity.as_str()], row.period))
        .collect();
    drop(entities);
    // A page read again (the progress of the read before was not kept) gives the rows again,
    // and every one has its publication. Of each entity and period, the rows with a
    // publication that come first in this call and tell, one for one and in the order they
    // were told, the last statements stored of it (their publication and what they state) are
    // the same statements again, and are left out: that keeps a page read three times from
    // being stored three times. It is the last statements that are compared, not any that has
    // the same publication: told A, B and then A again (one publication, or several), the last
    // A is a new statement and stays. Only where leaving them out shows nothing different: what
    // is shown from the instant the last of them is read from is the statement it repeats
    // already (a past read by its period after the ordinary intake that took the same rows is
    // read from its publication, before anything of them is shown, and is kept). A row with no
    // publication has nothing to tell it from the others, and goes the way below.
    type Statement = (i64, (Option<i64>, Vec<Option<FieldValue>>));
    /// A statement, with the instant its row is read from.
    type Reading = (Option<Statement>, Option<i64>);
    // What a row tells, with its publication; none for a row with no publication.
    let statement = |row: &DeclaredRow| -> Option<Statement> {
        let (end, fields) = row.states();
        Some((row.published_at?, (end, fields.to_vec())))
    };
    let mut runs: HashMap<(u32, i64), Vec<Reading>> = HashMap::new();
    for (row, key) in rows.iter().zip(&keys) {
        runs.entry(*key)
            .or_default()
            .push((statement(row), row.usable_from));
    }
    let repeated: HashMap<(u32, i64), usize> = runs
        .into_iter()
        .filter_map(|(key, run)| {
            let stored: Vec<Reading> = told
                .get(&key)?
                .iter()
                .map(|(from, kept)| match kept {
                    Told::Stored(kept) => (statement(kept), *from),
                    Told::Added(_) => (None, *from),
                })
                .collect();
            let longest = (1..=run.len().min(stored.len())).rev().find(|k| {
                let kept = &stored[stored.len() - k..];
                let same = run[..*k]
                    .iter()
                    .zip(kept)
                    .all(|(new, old)| new.0.is_some() && new.0 == old.0);
                // What is shown from the last of them on, among what is stored.
                let last = &run[*k - 1];
                let shown = stored
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, from))| from.zip(last.1).is_some_and(|(from, at)| from <= at))
                    .max_by_key(|(order, (_, from))| (*from, *order))
                    .map(|(_, (statement, _))| statement);
                same && shown == Some(&last.0)
            })?;
            Some((key, longest))
        })
        .collect();
    let mut run_seen: HashMap<(u32, i64), usize> = HashMap::new();
    for (row, key) in rows.into_iter().zip(keys) {
        // The leading rows of a run that tells again what was told last are left out
        // (see `repeated` above).
        let seen = run_seen.entry(key).or_insert(0);
        *seen += 1;
        if *seen <= repeated.get(&key).copied().unwrap_or(0) {
            continue;
        }
        // A row says nothing new when the instant it is read from already shows the same:
        // the row readable last by then (of two from the same instant, the later receipt)
        // states what it states. It is not compared with a row read only from a later
        // instant, nor with a held one, which no instant shows; left out against those, the
        // time between would show an older statement or nothing.
        //
        // And it is left out only where no later receipt can come to lie between the two:
        // when it is read from its own receipt (what is received afterwards in the ordinary
        // way is read later still), or from the very instant of the row it repeats (the
        // same statement received again). A row read from another time than its receipt (a
        // statement of the past, or one dated ahead) is kept even when it repeats: a row
        // received later may be read from between them, and a source that said A, B and A
        // again would otherwise be left showing B. A held row is compared with the held
        // row received last.
        let before = told.get(&key).and_then(|rows| match row.usable_from {
            Some(usable) => rows
                .iter()
                .enumerate()
                .filter(|(_, (from, _))| from.is_some_and(|from| from <= usable))
                .max_by_key(|(order, (from, _))| (*from, *order)),
            None => rows
                .iter()
                .enumerate()
                .rev()
                .find(|(_, (from, _))| from.is_none()),
        });
        let same = before.is_some_and(|(_, (from, kept))| {
            let states = match kept {
                Told::Stored(kept) => kept.states() == row.states(),
                Told::Added(at) => added[*at].states() == row.states(),
            };
            states && (*from == row.usable_from || row.usable_from == Some(row.fetched_at))
        });
        if !same {
            told.entry(key)
                .or_default()
                .push((row.usable_from, Told::Added(added.len())));
            added.push(row);
        }
    }
    let staged = DeclaredStaged {
        added: added.len(),
        same: total - added.len(),
    };
    Ok((added, staged))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::{DataPlane, Publication};

    const HOUR: i64 = 3_600_000_000;

    fn at(date: &str, hour: i64) -> i64 {
        i64::from(Date::parse(date).unwrap().0) * DAY_MICROS + hour * HOUR
    }

    fn day(date: &str) -> i64 {
        i64::from(Date::parse(date).unwrap().0)
    }

    fn visits() -> Declaration {
        Declaration {
            provider: "mock".to_owned(),
            dataset: "retail.footfall.d1".to_owned(),
            schema_version: 1,
            entity: "instrument".to_owned(),
            period: PeriodKind::Date,
            fields: vec![
                DeclaredField {
                    name: "visits".to_owned(),
                    kind: FieldKind::Decimal,
                    unit: Some("count".to_owned()),
                },
                DeclaredField {
                    name: "note".to_owned(),
                    kind: FieldKind::Text,
                    unit: None,
                },
            ],
            availability: Availability::NextDay,
            sealed: false,
        }
    }

    /// A row of `period` that the source published at 06:00 UTC of `published`, received an
    /// hour later and readable from the next UTC day.
    fn row(entity: &str, period: &str, published: &str, visits: f64, batch: u64) -> DeclaredRow {
        DeclaredRow {
            entity: entity.to_owned(),
            period: day(period),
            period_end: None,
            published_at: Some(at(published, 6)),
            fetched_at: at(published, 7),
            batch,
            usable_from: Some(at(published, 24)),
            fields: vec![Some(FieldValue::Decimal(visits)), None],
        }
    }

    fn add(plane: &DataPlane, declaration: &Declaration, rows: Vec<DeclaredRow>) -> DeclaredStaged {
        let mut ingest = plane.ingest().unwrap();
        let staged = ingest.add_declared(declaration, rows).unwrap();
        ingest.publish().unwrap();
        staged
    }

    fn read(plane: &DataPlane, name: &str, entity: &str) -> Vec<(i64, Option<i64>, Option<f64>)> {
        let view = plane.open_view().unwrap();
        let declared = view.declared(name).unwrap();
        let mut out = Vec::new();
        for chunk in declared.entity(entity) {
            let visits = chunk.decimals(0);
            for i in 0..chunk.len() {
                assert_eq!(chunk.entity(i), entity);
                out.push((chunk.period(i), chunk.usable_from(i), visits.get(i)));
            }
        }
        out
    }

    fn files(root: &Path, part: &str) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(root.join("data-plane/files"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(part))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn rows_are_only_added_and_a_value_stated_again_is_a_new_row() {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let declaration = visits();
        let name = declaration.relation();
        assert_eq!(name, "mock.retail.footfall.d1.v1");
        assert!(plane.open_view().unwrap().declared(&name).is_none());

        let first = vec![
            row("7203", "2026-01-29", "2026-01-30", 10.0, 1),
            row("7203", "2026-01-30", "2026-02-02", 11.0, 1),
            row("1301", "2026-01-30", "2026-02-02", 5.0, 1),
        ];
        assert_eq!(
            add(&plane, &declaration, first.clone()),
            DeclaredStaged { added: 3, same: 0 }
        );
        assert_eq!(
            read(&plane, &name, "7203"),
            vec![
                (day("2026-01-29"), Some(at("2026-01-31", 0)), Some(10.0)),
                (day("2026-01-30"), Some(at("2026-02-03", 0)), Some(11.0)),
            ]
        );
        assert!(read(&plane, &name, "9999").is_empty());

        // The same rows received again add nothing, and nothing is published.
        let mut again = first;
        for row in &mut again {
            row.batch = 2;
            row.fetched_at += DAY_MICROS;
        }
        let number = plane.current_number().unwrap();
        let mut ingest = plane.ingest().unwrap();
        assert_eq!(
            ingest.add_declared(&declaration, again).unwrap(),
            DeclaredStaged { added: 0, same: 3 }
        );
        assert_eq!(ingest.publish().unwrap(), Publication::Unchanged);
        assert_eq!(plane.current_number().unwrap(), number);

        // A value stated again is a new row, readable later; the earlier row stays. A row
        // without a time to read it from is held: it is stored and read by nothing.
        let mut held = row("7203", "2025-12-30", "2026-02-10", 9.0, 3);
        held.published_at = None;
        held.usable_from = None;
        assert_eq!(
            add(
                &plane,
                &declaration,
                vec![
                    row("7203", "2026-01-29", "2026-02-10", 10.5, 3),
                    row("7203", "2026-01-29", "2026-02-10", 10.5, 3),
                    held,
                ],
            ),
            DeclaredStaged { added: 2, same: 1 }
        );
        assert_eq!(
            read(&plane, &name, "7203"),
            vec![
                (day("2026-01-29"), Some(at("2026-01-31", 0)), Some(10.0)),
                (day("2026-01-30"), Some(at("2026-02-03", 0)), Some(11.0)),
                (day("2025-12-30"), None, Some(9.0)),
                (day("2026-01-29"), Some(at("2026-02-11", 0)), Some(10.5)),
            ]
        );
        let view = plane.open_view().unwrap();
        let declared = view.declared(&name).unwrap();
        assert_eq!(declared.rows(), 5);
        assert_eq!(
            declared.span(),
            Some((
                Date::parse("2026-01-31").unwrap(),
                Date::parse("2026-02-11").unwrap()
            ))
        );
        assert_eq!(declared.declaration(), &declaration);
        // The first value again is one more statement: it differs from the latest.
        drop(view);
        assert_eq!(
            add(
                &plane,
                &declaration,
                vec![row("7203", "2026-01-29", "2026-02-12", 10.0, 4)]
            ),
            DeclaredStaged { added: 1, same: 0 }
        );
    }

    /// A statement of one period (the day of `2026-01-29`) of entity `E`: published at hour
    /// `published` of the day `2026-02-01` (none for no publication), received at hour
    /// `fetched` of `2026-02-10 + order`'s day, read from the receipt (or held without a
    /// publication).
    fn statement(published: Option<i64>, fetched: i64, visits: f64, batch: u64) -> DeclaredRow {
        DeclaredRow {
            entity: "E".to_owned(),
            period: day("2026-01-29"),
            period_end: None,
            published_at: published.map(|hour| at("2026-02-01", hour)),
            fetched_at: at("2026-02-10", fetched),
            batch,
            usable_from: published
                .map(|hour| at("2026-02-01", hour).max(at("2026-02-10", fetched))),
            fields: vec![Some(FieldValue::Decimal(visits)), None],
        }
    }

    /// What the rows stored show at hour `hour` of `2026-02-10 + days`: the row read from the
    /// latest instant by then, the later stored of two from the same instant.
    fn shown_at(plane: &DataPlane, name: &str, days: i64, hour: i64) -> Option<f64> {
        let at = at("2026-02-10", hour) + days * DAY_MICROS;
        read(plane, name, "E")
            .into_iter()
            .enumerate()
            .filter_map(|(order, (_, from, value))| {
                Some((from.filter(|from| *from <= at)?, order, value))
            })
            .max_by_key(|(from, order, _)| (*from, *order))
            .and_then(|(_, _, value)| value)
    }

    /// A page read again and again (what a fetch says again after the progress of the one
    /// before was lost) is stored once; what is told again after something else was told is
    /// a new statement and stays, so the last of A, B and A again is what is shown.
    #[test]
    fn a_page_read_again_adds_nothing_but_a_value_that_returns_stays() {
        let name = visits().relation();
        let page = |fetched: i64, batch: u64| {
            vec![
                statement(Some(7), fetched, 60.0, batch),
                statement(Some(7), fetched, 65.0, batch),
            ]
        };
        let new = |plane: &DataPlane, rows| add(plane, &visits(), rows);
        // The same page, read five times.
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        assert_eq!(
            new(&plane, page(8, 1)),
            DeclaredStaged { added: 2, same: 0 }
        );
        for (fetched, batch) in [(9, 2), (10, 3), (11, 4), (12, 5)] {
            assert_eq!(
                new(&plane, page(fetched, batch)),
                DeclaredStaged { added: 0, same: 2 },
                "read at {fetched}"
            );
        }
        let view = plane.open_view().unwrap();
        let declared = view.declared(&name).unwrap();
        // The count of the rows, the total of the rows listed and the end of the span.
        assert_eq!(declared.rows(), 2);
        assert_eq!(
            declared.span(),
            Some((
                Date::parse("2026-02-10").unwrap(),
                Date::parse("2026-02-10").unwrap()
            ))
        );
        drop(view);
        assert_eq!(read(&plane, &name, "E").len(), 2);
        assert_eq!(shown_at(&plane, &name, 0, 23), Some(65.0));
        // The page with something new at its end: only the new row is added.
        let mut longer = page(13, 6);
        longer.push(statement(Some(7), 13, 70.0, 6));
        assert_eq!(new(&plane, longer), DeclaredStaged { added: 1, same: 2 });
        assert_eq!(shown_at(&plane, &name, 0, 23), Some(70.0));

        // A, B and A again of one publication, in three receipts: the last A stands.
        for published in [Some(7), None] {
            let root = tempfile::tempdir().unwrap();
            let plane = DataPlane::new(root.path());
            for (fetched, value, batch) in [(8, 10.0, 1), (9, 11.0, 2), (10, 10.0, 3)] {
                assert_eq!(
                    new(&plane, vec![statement(published, fetched, value, batch)]),
                    DeclaredStaged { added: 1, same: 0 },
                    "{published:?} {value}"
                );
            }
            if published.is_some() {
                assert_eq!(shown_at(&plane, &name, 0, 9), Some(11.0));
                assert_eq!(shown_at(&plane, &name, 0, 23), Some(10.0));
            }
            // And once more A: the same as the last.
            let again = new(&plane, vec![statement(published, 11, 10.0, 4)]);
            assert_eq!(again.added + again.same, 1);
            if published.is_some() {
                assert_eq!(again, DeclaredStaged { added: 0, same: 1 });
                assert_eq!(shown_at(&plane, &name, 0, 23), Some(10.0));
            }
        }
        // A, B and A again in one call, of one publication, and of three.
        for hours in [[7, 7, 7], [5, 6, 7]] {
            let root = tempfile::tempdir().unwrap();
            let plane = DataPlane::new(root.path());
            let rows = vec![
                statement(Some(hours[0]), 8, 10.0, 1),
                statement(Some(hours[1]), 8, 11.0, 1),
                statement(Some(hours[2]), 8, 10.0, 1),
            ];
            assert_eq!(new(&plane, rows), DeclaredStaged { added: 3, same: 0 });
            assert_eq!(shown_at(&plane, &name, 0, 23), Some(10.0), "{hours:?}");
            // That page, read again: it says what was told last and what came before it.
            let rows = vec![
                statement(Some(hours[0]), 9, 10.0, 2),
                statement(Some(hours[1]), 9, 11.0, 2),
                statement(Some(hours[2]), 9, 10.0, 2),
            ];
            new(&plane, rows);
            assert_eq!(
                shown_at(&plane, &name, 0, 23),
                Some(10.0),
                "{hours:?} again"
            );
        }
    }

    /// A statement published at hour `published` and received at hour `fetched` of
    /// `2026-02-10`, read from the later of the two (an ordinary intake) or from its
    /// publication (the past, read by its period).
    fn told(published: i64, fetched: i64, past: bool, visits: f64, batch: u64) -> DeclaredRow {
        let (published_at, fetched_at) = (at("2026-02-10", published), at("2026-02-10", fetched));
        DeclaredRow {
            entity: "E".to_owned(),
            period: day("2026-01-29"),
            period_end: None,
            published_at: Some(published_at),
            fetched_at,
            batch,
            usable_from: Some(if past {
                published_at
            } else {
                published_at.max(fetched_at)
            }),
            fields: vec![Some(FieldValue::Decimal(visits)), None],
        }
    }

    /// What a past read by its period after an ordinary intake does: the row is read from its
    /// publication (the promise of data.md 4.23), however the statement was taken before, and
    /// asked again it adds nothing.
    #[test]
    fn a_past_read_by_period_stays_read_from_its_publication_after_an_ordinary_intake() {
        let name = visits().relation();
        let ask = |plane: &DataPlane, rows| add(plane, &visits(), rows);
        // A single statement, then a page that says one period twice.
        for values in [vec![10.0], vec![60.0, 65.0]] {
            let root = tempfile::tempdir().unwrap();
            let plane = DataPlane::new(root.path());
            let rows = |fetched: i64, past: bool, batch: u64| -> Vec<DeclaredRow> {
                values
                    .iter()
                    .map(|visits| told(10, fetched, past, *visits, batch))
                    .collect()
            };
            let last = *values.last().unwrap();
            let n = values.len();
            // 1. Received at 11:00 in the ordinary way: nothing at 10:30.
            assert_eq!(ask(&plane, rows(11, false, 1)).added, n);
            assert_eq!(shown_at(&plane, &name, 0, 10), None);
            assert_eq!(shown_at(&plane, &name, 0, 11), Some(last));
            // 2. The same, asked at 12:00 for its period (the past): read from 10:00.
            assert_eq!(
                ask(&plane, rows(12, true, 2)),
                DeclaredStaged { added: n, same: 0 }
            );
            assert_eq!(shown_at(&plane, &name, 0, 10), Some(last));
            // 3. That again, once and again: the values and the number of rows stay.
            for (fetched, batch) in [(13, 3), (14, 4), (15, 5)] {
                assert_eq!(
                    ask(&plane, rows(fetched, true, batch)),
                    DeclaredStaged { added: 0, same: n },
                    "read at {fetched}"
                );
                assert_eq!(shown_at(&plane, &name, 0, 10), Some(last));
                assert_eq!(read(&plane, &name, "E").len(), 2 * n);
            }
        }
    }

    #[test]
    fn a_month_is_one_segment_and_a_month_without_new_rows_keeps_its_file() {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let declaration = visits();
        add(
            &plane,
            &declaration,
            vec![
                row("7203", "2026-01-29", "2026-01-30", 10.0, 1),
                row("7203", "2026-01-30", "2026-02-02", 11.0, 1),
            ],
        );
        let before = files(root.path(), "footfall.d1.v1-");
        assert_eq!(before.len(), 3, "{before:?}");
        add(
            &plane,
            &declaration,
            vec![row("1301", "2026-02-03", "2026-02-04", 5.0, 2)],
        );
        let after = files(root.path(), "footfall.d1.v1-");
        // January's segment and the declaration are the same files; February's is new.
        assert_eq!(after.len(), 3, "{after:?}");
        let kept: Vec<&String> = after.iter().filter(|name| before.contains(name)).collect();
        assert_eq!(kept.len(), 2, "{after:?}");
        assert!(kept.iter().any(|name| name.ends_with(".json")));
        let view = plane.open_view().unwrap();
        let chunks = view.declared(&declaration.relation()).unwrap().all();
        assert_eq!(
            chunks.iter().map(DeclaredChunk::len).collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(chunks[1].entity(0), "1301");
        assert_eq!(chunks[1].entity(1), "7203");
    }

    #[test]
    fn a_declaration_may_add_fields_at_the_end_and_nothing_else() {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let declaration = visits();
        add(
            &plane,
            &declaration,
            vec![row("7203", "2026-01-29", "2026-01-30", 10.0, 1)],
        );

        let mut retyped = declaration.clone();
        retyped.fields[0].kind = FieldKind::Integer;
        let mut reunited = declaration.clone();
        reunited.fields[0].unit = Some("people".to_owned());
        let mut timed = declaration.clone();
        timed.period = PeriodKind::Time;
        // From when the stored instants may be read: changing it would change what past
        // decisions could read.
        let mut sooner = declaration.clone();
        sooner.availability = Availability::Instant;
        for changed in [retyped, reunited, timed, sooner] {
            let mut ingest = plane.ingest().unwrap();
            assert!(matches!(
                ingest.add_declared(&changed, Vec::new()),
                Err(Error::Rejected(Rejection::DeclaredSchemaChanged))
            ));
        }

        let mut wider = declaration.clone();
        wider.fields.push(DeclaredField {
            name: "open".to_owned(),
            kind: FieldKind::Flag,
            unit: None,
        });
        let mut next = row("7203", "2026-01-30", "2026-02-02", 11.0, 2);
        next.fields.push(Some(FieldValue::Flag(true)));
        assert_eq!(
            add(&plane, &wider, vec![next]),
            DeclaredStaged { added: 1, same: 0 }
        );
        let view = plane.open_view().unwrap();
        let declared = view.declared(&wider.relation()).unwrap();
        assert_eq!(declared.declaration(), &wider);
        let rows: Vec<Option<FieldValue>> = declared
            .entity("7203")
            .iter()
            .flat_map(|chunk| (0..chunk.len()).map(|i| chunk.value(2, i)))
            .collect();
        assert_eq!(rows, [None, Some(FieldValue::Flag(true))]);
        // The earlier declaration's file is no longer referenced.
        drop(view);
        add(
            &plane,
            &wider,
            vec![{
                let mut row = row("7203", "2026-02-02", "2026-02-03", 12.0, 3);
                row.fields.push(None);
                row
            }],
        );
        assert_eq!(files(root.path(), "-declaration-").len(), 1);

        // Another schema version is another relation, beside this one.
        let mut second = declaration.clone();
        second.schema_version = 2;
        second.fields[0].kind = FieldKind::Integer;
        let mut row = row("7203", "2026-01-29", "2026-01-30", 0.0, 4);
        row.fields[0] = Some(FieldValue::Integer(10));
        add(&plane, &second, vec![row]);
        let view = plane.open_view().unwrap();
        assert_eq!(
            view.declared_relations()
                .map(|declared| declared.declaration().relation())
                .collect::<Vec<_>>(),
            ["mock.retail.footfall.d1.v1", "mock.retail.footfall.d1.v2"]
        );
    }

    #[test]
    fn rows_and_declarations_that_do_not_fit_are_refused_whole() {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let declaration = visits();
        let good = row("7203", "2026-01-29", "2026-01-30", 10.0, 1);
        let mut short = good.clone();
        short.fields.pop();
        let mut mistyped = good.clone();
        mistyped.fields[0] = Some(FieldValue::Integer(1));
        let mut unbounded = good.clone();
        unbounded.fields[0] = Some(FieldValue::Decimal(f64::NAN));
        let mut backwards = good.clone();
        backwards.period_end = Some(good.period - 1);
        let mut unnamed = good.clone();
        unnamed.entity.clear();
        for bad in [short, mistyped, unbounded, backwards, unnamed] {
            let mut ingest = plane.ingest().unwrap();
            assert!(matches!(
                ingest.add_declared(&declaration, vec![good.clone(), bad]),
                Err(Error::Rejected(Rejection::DeclaredInvalidRow))
            ));
            assert_eq!(ingest.publish().unwrap(), Publication::Unchanged);
        }

        let mut dotted = declaration.clone();
        dotted.provider = "mock.two".to_owned();
        let mut reserved = declaration.clone();
        reserved.fields[1].name = "period".to_owned();
        let mut twice = declaration.clone();
        twice.fields[1].name = "visits".to_owned();
        let mut empty = declaration.clone();
        empty.fields.clear();
        let mut unversioned = declaration.clone();
        unversioned.schema_version = 0;
        for bad in [dotted, reserved, twice, empty, unversioned] {
            let mut ingest = plane.ingest().unwrap();
            assert!(matches!(
                ingest.add_declared(&bad, Vec::new()),
                Err(Error::Rejected(Rejection::DeclaredInvalidDeclaration))
            ));
        }

        // Sealed files are asked for and the Data Plane's sealing is off.
        let mut sealed = declaration;
        sealed.sealed = true;
        let mut ingest = plane.ingest().unwrap();
        assert!(matches!(
            ingest.add_declared(&sealed, vec![good]),
            Err(Error::Rejected(Rejection::DeclaredSealingOff))
        ));
    }

    #[test]
    fn a_relation_whose_declaration_this_build_cannot_read_is_handed_on_with_its_files() {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let declaration = visits();
        add(
            &plane,
            &declaration,
            vec![row("7203", "2026-01-29", "2026-01-30", 10.0, 1)],
        );
        // As a later build would have written it: a kind of field this build does not know.
        let stored = files(root.path(), "-declaration-");
        let path = root.path().join("data-plane/files").join(&stored[0]);
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace("\"decimal\"", "\"matrix\"")).unwrap();
        assert!(
            plane
                .open_view()
                .unwrap()
                .declared(&declaration.relation())
                .is_none()
        );

        // A publish of something else keeps the relation's entries and files.
        let before = files(root.path(), "footfall.d1.v1-");
        let mut other = declaration.clone();
        other.dataset = "other".to_owned();
        add(
            &plane,
            &other,
            vec![row("7203", "2026-01-29", "2026-01-30", 1.0, 2)],
        );
        assert_eq!(files(root.path(), "footfall.d1.v1-"), before);
        fs::write(&path, text).unwrap();
        assert_eq!(
            read(&plane, &declaration.relation(), "7203"),
            vec![(day("2026-01-29"), Some(at("2026-01-31", 0)), Some(10.0))]
        );
    }

    #[test]
    fn rows_of_instants_keep_their_periods() {
        let root = tempfile::tempdir().unwrap();
        let plane = DataPlane::new(root.path());
        let mut declaration = visits();
        declaration.dataset = "ticks".to_owned();
        declaration.entity = "market".to_owned();
        declaration.period = PeriodKind::Time;
        let mut row = row("*", "2026-01-29", "2026-01-29", 1.5, 1);
        row.period = at("2026-01-29", 3) + 1;
        row.period_end = Some(at("2026-01-29", 4));
        row.usable_from = Some(row.fetched_at);
        add(&plane, &declaration, vec![row.clone()]);
        let view = plane.open_view().unwrap();
        let chunks = view.declared(&declaration.relation()).unwrap().entity("*");
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].period(0), row.period);
        assert_eq!(chunks[0].period_end(0), row.period_end);
        assert_eq!(chunks[0].published_at(0), row.published_at);
        assert_eq!(chunks[0].fetched_at(0), row.fetched_at);
        assert_eq!(chunks[0].batch(0), 1);
        assert_eq!(chunks[0].usable_from(0), Some(row.fetched_at));
    }
}
