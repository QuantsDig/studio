//! The Data Plane relations: their Arrow layout and conversion of staged rows.
//!
//! Instrument-keyed relations store `instrument` (the position in the view's instrument
//! dictionary) as the first column and the date as the second, sorted by `(instrument, date)`,
//! so that one instrument's date range is a contiguous slice of every column. Date-keyed
//! relations store the date first and are sorted by it.

use std::borrow::Cow;
use std::fmt::Debug;
use std::sync::Arc;

use arrow_array::cast::AsArray;
use arrow_array::types::{
    Date32Type, Float64Type, Int32Type, TimestampMicrosecondType, UInt8Type, UInt32Type, UInt64Type,
};
use arrow_array::{
    Array, ArrayRef, BooleanArray, Date32Array, DictionaryArray, Float64Array, Int32Array,
    RecordBatch, StringArray, TimestampMicrosecondArray, UInt8Array, UInt32Array, UInt64Array,
};
use arrow_schema::{DataType, Field, Schema, SchemaRef, TimeUnit};
use serde_json::{Map, Value, json};

use crate::date::Date;
use crate::error::Result;
use crate::store::Segment;

pub(crate) trait Relation {
    const NAME: &'static str;
    const DATE_COLUMN: &'static str;
    /// Whether the relation's segments are bucketed by calendar month of the date column
    /// (the instrument-keyed relations; docs/spec/data.md §3). The others keep one row per
    /// date in date order, so a date window already reads one contiguous range.
    const MONTHLY: bool = false;
    type Key: Copy + Ord + Debug;
    type Row: Clone + PartialEq;

    fn schema() -> SchemaRef;
    fn key_date(key: Self::Key) -> i32;
    /// The date of each row of a segment, by which the segment's range and its month are
    /// known: the date column, unless the relation's key holds a time instead.
    fn segment_dates(batch: &RecordBatch) -> Cow<'_, [i32]> {
        Cow::Borrowed(
            batch
                .column_by_name(Self::DATE_COLUMN)
                .expect("date column")
                .as_primitive::<Date32Type>()
                .values(),
        )
    }
    fn to_batch(rows: &[(Self::Key, Self::Row)]) -> Result<RecordBatch>;
    fn rows(batch: &RecordBatch) -> Vec<(Self::Key, Self::Row)>;
    /// The keys of a batch's rows, read from the key columns only.
    fn keys(batch: &RecordBatch) -> Vec<Self::Key>;
    fn key_json(key: Self::Key, instruments: &[String]) -> Value;
    /// The row's value columns as a JSON object, for the change log.
    fn row_json(row: &Self::Row) -> Map<String, Value>;
    /// A change-log entry kind recorded when this row is newly stored.
    fn stored_note(_row: &Self::Row) -> Option<&'static str> {
        None
    }
}

/// The columns a chunk reads: a record batch (a mapped plain segment), or a sealed segment,
/// whose columns are decrypted when first read.
#[derive(Clone, Copy)]
enum Columns<'a> {
    Batch(&'a RecordBatch),
    Sealed(&'a crate::sealed::Sealed),
}

impl<'a> Columns<'a> {
    fn column(self, c: usize) -> &'a ArrayRef {
        match self {
            Columns::Batch(batch) => batch.column(c),
            Columns::Sealed(sealed) => sealed.column(c),
        }
    }

    fn batch(self) -> &'a RecordBatch {
        match self {
            Columns::Batch(batch) => batch,
            Columns::Sealed(sealed) => sealed.batch(),
        }
    }

    /// Reads the columns `cs` of a sealed segment through one opening of its file (a mapped segment has nothing to open).
    fn together(self, cs: &[usize]) {
        if let Columns::Sealed(sealed) = self {
            sealed.together(cs);
        }
    }
}

impl Debug for Columns<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Columns::Batch(batch) => batch.fmt(f),
            Columns::Sealed(_) => f.write_str("sealed segment"),
        }
    }
}

/// Rows `start..start + len` of one segment. Column data is never copied.
#[derive(Clone, Copy, Debug)]
pub struct Chunk<'a> {
    segment: Columns<'a>,
    start: usize,
    len: usize,
}

/// The chunks of one selection, in ascending key order.
pub type Chunks<'a> = Vec<Chunk<'a>>;

impl<'a> Chunk<'a> {
    pub(crate) fn new(segment: &'a Segment, start: usize, len: usize) -> Self {
        Chunk {
            segment: match segment {
                Segment::Plain(batch) => Columns::Batch(batch),
                Segment::Sealed(sealed) => Columns::Sealed(sealed),
            },
            start,
            len,
        }
    }

    fn whole(batch: &'a RecordBatch) -> Self {
        Chunk {
            segment: Columns::Batch(batch),
            start: 0,
            len: batch.num_rows(),
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The whole segment; this chunk is `rows()` of it.
    pub fn segment(&self) -> &'a RecordBatch {
        self.segment.batch()
    }

    pub fn rows(&self) -> std::ops::Range<usize> {
        self.start..self.start + self.len
    }

    /// These rows as a record batch (new column handles; the data is still not copied).
    pub fn to_batch(&self) -> RecordBatch {
        self.segment.batch().slice(self.start, self.len)
    }

    /// The columns `cs` are about to be read: a sealed segment reads them through one opening of its file.
    fn together(&self, cs: &[usize]) {
        self.segment.together(cs);
    }

    fn dates(&self, column: usize) -> &'a [i32] {
        &self
            .segment
            .column(column)
            .as_primitive::<Date32Type>()
            .values()[self.rows()]
    }

    fn f64s(&self, column: usize) -> &'a [f64] {
        &self
            .segment
            .column(column)
            .as_primitive::<Float64Type>()
            .values()[self.rows()]
    }

    fn nullable_f64(&self, column: usize) -> NullableF64<'a> {
        NullableF64 {
            array: self.segment.column(column).as_primitive::<Float64Type>(),
            offset: self.start,
        }
    }
}

/// A nullable f64 column of a chunk, indexed from the chunk's first row.
#[derive(Clone, Copy, Debug)]
pub struct NullableF64<'a> {
    array: &'a Float64Array,
    offset: usize,
}

impl<'a> NullableF64<'a> {
    pub(crate) fn of(array: &'a Float64Array, offset: usize) -> Self {
        NullableF64 { array, offset }
    }

    pub fn get(&self, i: usize) -> Option<f64> {
        optional_f64(self.array, self.offset + i)
    }
}

/// Key of an instrument-keyed relation: (instrument dictionary position, date).
pub(crate) type InstrumentKey = (u32, i32);

fn instrument_schema(date_column: &str, values: Vec<Field>) -> SchemaRef {
    let mut fields = vec![
        Field::new("instrument", DataType::UInt32, false),
        Field::new(date_column, DataType::Date32, false),
    ];
    fields.extend(values);
    Arc::new(Schema::new(fields))
}

fn instrument_key_columns<R>(rows: &[(InstrumentKey, R)]) -> Vec<ArrayRef> {
    vec![
        Arc::new(UInt32Array::from_iter_values(
            rows.iter().map(|((i, _), _)| *i),
        )),
        Arc::new(Date32Array::from_iter_values(
            rows.iter().map(|((_, d), _)| *d),
        )),
    ]
}

fn instrument_keys(batch: &RecordBatch) -> impl Iterator<Item = InstrumentKey> + '_ {
    let instruments = batch.column(0).as_primitive::<UInt32Type>().values();
    let dates = batch.column(1).as_primitive::<Date32Type>().values();
    instruments.iter().copied().zip(dates.iter().copied())
}

fn instrument_key_json(key: InstrumentKey, instruments: &[String], date_column: &str) -> Value {
    json!({
        "instrument_id": instruments[key.0 as usize],
        date_column: Date(key.1),
    })
}

fn optional_f64(array: &Float64Array, i: usize) -> Option<f64> {
    array.is_valid(i).then(|| array.value(i))
}

fn batch(schema: SchemaRef, columns: Vec<ArrayRef>) -> Result<RecordBatch> {
    Ok(RecordBatch::try_new(schema, columns)?)
}

/// One priced daily row (unadjusted).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Bar {
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: Option<f64>,
    /// The turnover (J-Quants `Va`) in yen.
    pub turnover: Option<f64>,
}

pub(crate) struct DailyMarket;

impl Relation for DailyMarket {
    const NAME: &'static str = "daily_market";
    const MONTHLY: bool = true;
    const DATE_COLUMN: &'static str = "session_date";
    type Key = InstrumentKey;
    type Row = Bar;

    fn schema() -> SchemaRef {
        instrument_schema(
            Self::DATE_COLUMN,
            vec![
                Field::new("open", DataType::Float64, false),
                Field::new("high", DataType::Float64, false),
                Field::new("low", DataType::Float64, false),
                Field::new("close", DataType::Float64, false),
                Field::new("volume", DataType::Float64, true),
                Field::new("turnover", DataType::Float64, true),
            ],
        )
    }

    fn key_date(key: InstrumentKey) -> i32 {
        key.1
    }

    fn keys(batch: &RecordBatch) -> Vec<InstrumentKey> {
        instrument_keys(batch).collect()
    }

    fn to_batch(rows: &[(InstrumentKey, Bar)]) -> Result<RecordBatch> {
        let mut columns = instrument_key_columns(rows);
        for price in [
            |b: &Bar| b.open,
            |b: &Bar| b.high,
            |b: &Bar| b.low,
            |b: &Bar| b.close,
        ] {
            columns.push(Arc::new(Float64Array::from_iter_values(
                rows.iter().map(|(_, bar)| price(bar)),
            )));
        }
        for value in [|b: &Bar| b.volume, |b: &Bar| b.turnover] {
            columns.push(Arc::new(Float64Array::from_iter(
                rows.iter().map(|(_, bar)| value(bar)),
            )));
        }
        batch(Self::schema(), columns)
    }

    fn rows(batch: &RecordBatch) -> Vec<(InstrumentKey, Bar)> {
        let bars = BarColumns::new(&Chunk::whole(batch));
        instrument_keys(batch)
            .enumerate()
            .map(|(i, key)| {
                let bar = Bar {
                    open: bars.open[i],
                    high: bars.high[i],
                    low: bars.low[i],
                    close: bars.close[i],
                    volume: bars.volume.get(i),
                    turnover: bars.turnover.get(i),
                };
                (key, bar)
            })
            .collect()
    }

    fn key_json(key: InstrumentKey, instruments: &[String]) -> Value {
        instrument_key_json(key, instruments, Self::DATE_COLUMN)
    }

    fn row_json(bar: &Bar) -> Map<String, Value> {
        let mut row = Map::new();
        row.insert("open".into(), json!(bar.open));
        row.insert("high".into(), json!(bar.high));
        row.insert("low".into(), json!(bar.low));
        row.insert("close".into(), json!(bar.close));
        row.insert("volume".into(), json!(bar.volume));
        row.insert("turnover".into(), json!(bar.turnover));
        row
    }
}

/// Zero-copy column views of a `daily_market` chunk.
pub struct BarColumns<'a> {
    pub session_dates: &'a [i32],
    pub open: &'a [f64],
    pub high: &'a [f64],
    pub low: &'a [f64],
    pub close: &'a [f64],
    pub volume: NullableF64<'a>,
    pub turnover: NullableF64<'a>,
}

impl<'a> BarColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        chunk.together(&[1, 2, 3, 4, 5, 6, 7]);
        BarColumns {
            session_dates: chunk.dates(1),
            open: chunk.f64s(2),
            high: chunk.f64s(3),
            low: chunk.f64s(4),
            close: chunk.f64s(5),
            volume: chunk.nullable_f64(6),
            turnover: chunk.nullable_f64(7),
        }
    }

    /// Only the session dates and closes of a `daily_market` chunk (what the population
    /// rules read per cell), without the other column handles.
    pub fn closes(chunk: &Chunk<'a>) -> (&'a [i32], &'a [f64]) {
        chunk.together(&[1, 5]);
        (chunk.dates(1), chunk.f64s(5))
    }
}

pub(crate) struct DailyAdjustment;

impl Relation for DailyAdjustment {
    const NAME: &'static str = "daily_adjustment";
    const MONTHLY: bool = true;
    const DATE_COLUMN: &'static str = "session_date";
    type Key = InstrumentKey;
    type Row = Option<f64>;

    fn schema() -> SchemaRef {
        instrument_schema(
            Self::DATE_COLUMN,
            vec![Field::new("adjustment_factor", DataType::Float64, true)],
        )
    }

    fn key_date(key: InstrumentKey) -> i32 {
        key.1
    }

    fn keys(batch: &RecordBatch) -> Vec<InstrumentKey> {
        instrument_keys(batch).collect()
    }

    fn to_batch(rows: &[(InstrumentKey, Option<f64>)]) -> Result<RecordBatch> {
        let mut columns = instrument_key_columns(rows);
        columns.push(Arc::new(Float64Array::from_iter(
            rows.iter().map(|(_, factor)| *factor),
        )));
        batch(Self::schema(), columns)
    }

    fn rows(batch: &RecordBatch) -> Vec<(InstrumentKey, Option<f64>)> {
        let factors = FactorColumns::new(&Chunk::whole(batch)).adjustment_factor;
        instrument_keys(batch)
            .enumerate()
            .map(|(i, key)| (key, factors.get(i)))
            .collect()
    }

    fn key_json(key: InstrumentKey, instruments: &[String]) -> Value {
        instrument_key_json(key, instruments, Self::DATE_COLUMN)
    }

    fn row_json(factor: &Option<f64>) -> Map<String, Value> {
        let mut row = Map::new();
        row.insert("adjustment_factor".into(), json!(factor));
        row
    }

    fn stored_note(factor: &Option<f64>) -> Option<&'static str> {
        factor.is_none().then_some("adjustment_factor_null")
    }
}

/// Zero-copy column views of a `daily_adjustment` chunk.
pub struct FactorColumns<'a> {
    pub session_dates: &'a [i32],
    pub adjustment_factor: NullableF64<'a>,
}

impl<'a> FactorColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        chunk.together(&[1, 2]);
        FactorColumns {
            session_dates: chunk.dates(1),
            adjustment_factor: chunk.nullable_f64(2),
        }
    }
}

pub(crate) struct SourceNullOhlc;

impl Relation for SourceNullOhlc {
    const NAME: &'static str = "source_null_ohlc";
    const MONTHLY: bool = true;
    const DATE_COLUMN: &'static str = "session_date";
    type Key = InstrumentKey;
    type Row = ();

    fn schema() -> SchemaRef {
        instrument_schema(Self::DATE_COLUMN, vec![])
    }

    fn key_date(key: InstrumentKey) -> i32 {
        key.1
    }

    fn keys(batch: &RecordBatch) -> Vec<InstrumentKey> {
        instrument_keys(batch).collect()
    }

    fn to_batch(rows: &[(InstrumentKey, ())]) -> Result<RecordBatch> {
        batch(Self::schema(), instrument_key_columns(rows))
    }

    fn rows(batch: &RecordBatch) -> Vec<(InstrumentKey, ())> {
        instrument_keys(batch).map(|key| (key, ())).collect()
    }

    fn key_json(key: InstrumentKey, instruments: &[String]) -> Value {
        instrument_key_json(key, instruments, Self::DATE_COLUMN)
    }

    fn row_json(_: &()) -> Map<String, Value> {
        Map::new()
    }
}

#[derive(Clone, PartialEq, Debug)]
pub(crate) struct ClassificationRow {
    pub code: String,
    pub name: Option<String>,
    pub sector33_code: Option<String>,
    pub sector33_name: Option<String>,
    pub market_code: Option<String>,
    pub product_category: Option<String>,
    pub scale_category: Option<String>,
    pub margin_code: Option<String>,
}

pub(crate) struct Classification;

const CLASSIFICATION_TEXT: [&str; 7] = [
    "name",
    "sector33_code",
    "sector33_name",
    "market_code",
    "product_category",
    "scale_category",
    "margin_code",
];

impl ClassificationRow {
    fn texts(&self) -> [&Option<String>; 7] {
        [
            &self.name,
            &self.sector33_code,
            &self.sector33_name,
            &self.market_code,
            &self.product_category,
            &self.scale_category,
            &self.margin_code,
        ]
    }
}

fn dictionary_type() -> DataType {
    DataType::Dictionary(Box::new(DataType::Int32), Box::new(DataType::Utf8))
}

fn dictionary_text(array: &ArrayRef, i: usize) -> Option<String> {
    let dictionary = array.as_dictionary::<Int32Type>();
    let values = dictionary.values().as_string::<i32>();
    dictionary
        .is_valid(i)
        .then(|| values.value(dictionary.keys().value(i) as usize).to_owned())
}

impl Relation for Classification {
    const NAME: &'static str = "classification";
    const MONTHLY: bool = true;
    const DATE_COLUMN: &'static str = "effective_from";
    type Key = InstrumentKey;
    type Row = ClassificationRow;

    /// Text columns are dictionary-encoded so repeated values are stored once per segment.
    fn schema() -> SchemaRef {
        let mut fields = vec![Field::new("code", dictionary_type(), false)];
        fields.extend(
            CLASSIFICATION_TEXT
                .iter()
                .map(|name| Field::new(*name, dictionary_type(), true)),
        );
        instrument_schema(Self::DATE_COLUMN, fields)
    }

    fn key_date(key: InstrumentKey) -> i32 {
        key.1
    }

    fn keys(batch: &RecordBatch) -> Vec<InstrumentKey> {
        instrument_keys(batch).collect()
    }

    fn to_batch(rows: &[(InstrumentKey, ClassificationRow)]) -> Result<RecordBatch> {
        let mut columns = instrument_key_columns(rows);
        let code: DictionaryArray<Int32Type> = rows
            .iter()
            .map(|(_, row)| Some(row.code.as_str()))
            .collect();
        columns.push(Arc::new(code));
        for i in 0..CLASSIFICATION_TEXT.len() {
            let text: DictionaryArray<Int32Type> = rows
                .iter()
                .map(|(_, row)| row.texts()[i].as_deref())
                .collect();
            columns.push(Arc::new(text));
        }
        batch(Self::schema(), columns)
    }

    fn rows(batch: &RecordBatch) -> Vec<(InstrumentKey, ClassificationRow)> {
        let column = |i: usize| batch.column(i);
        instrument_keys(batch)
            .enumerate()
            .map(|(i, key)| {
                let row = ClassificationRow {
                    code: dictionary_text(column(2), i).unwrap_or_default(),
                    name: dictionary_text(column(3), i),
                    sector33_code: dictionary_text(column(4), i),
                    sector33_name: dictionary_text(column(5), i),
                    market_code: dictionary_text(column(6), i),
                    product_category: dictionary_text(column(7), i),
                    scale_category: dictionary_text(column(8), i),
                    margin_code: dictionary_text(column(9), i),
                };
                (key, row)
            })
            .collect()
    }

    fn key_json(key: InstrumentKey, instruments: &[String]) -> Value {
        instrument_key_json(key, instruments, Self::DATE_COLUMN)
    }

    fn row_json(row: &ClassificationRow) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("code".into(), json!(row.code));
        for (name, value) in CLASSIFICATION_TEXT.iter().zip(row.texts()) {
            map.insert((*name).into(), json!(value));
        }
        map
    }
}

impl Classification {
    /// The layout of format 2, before `margin_code` (the last column): read only by the
    /// upgrade to format 3 ([`crate::DataPlane::upgrade`]).
    pub(crate) fn schema_before_margin() -> SchemaRef {
        let schema = Self::schema();
        let fields = schema.fields();
        Arc::new(Schema::new(fields[..fields.len() - 1].to_vec()))
    }

    /// A format-2 segment with its `margin_code` column added: `margin(key)` per row.
    pub(crate) fn with_margin(
        before: &RecordBatch,
        mut margin: impl FnMut(InstrumentKey) -> Option<String>,
    ) -> Result<RecordBatch> {
        let codes: Vec<Option<String>> = instrument_keys(before).map(&mut margin).collect();
        let column: DictionaryArray<Int32Type> = codes.iter().map(Option::as_deref).collect();
        let mut columns = before.columns().to_vec();
        columns.push(Arc::new(column));
        batch(Self::schema(), columns)
    }

    /// The keys of a segment of either format, from the key columns.
    pub(crate) fn segment_keys(batch: &RecordBatch) -> Vec<InstrumentKey> {
        instrument_keys(batch).collect()
    }
}

/// A dictionary-encoded text column of a chunk, indexed from the chunk's first row.
#[derive(Clone, Copy, Debug)]
pub struct TextColumn<'a> {
    array: &'a DictionaryArray<Int32Type>,
    values: &'a StringArray,
    offset: usize,
}

impl<'a> TextColumn<'a> {
    fn new(chunk: &Chunk<'a>, column: usize) -> Self {
        let array = chunk.segment.column(column).as_dictionary::<Int32Type>();
        TextColumn {
            array,
            values: array.values().as_string::<i32>(),
            offset: chunk.start,
        }
    }

    pub fn get(&self, i: usize) -> Option<&'a str> {
        let i = self.offset + i;
        self.array
            .is_valid(i)
            .then(|| self.values.value(self.array.keys().value(i) as usize))
    }

    /// The dictionary key of row `i` (`None` when null): rows with the same key hold the
    /// same text, so a caller can decide once per key.
    pub fn key(&self, i: usize) -> Option<i32> {
        let i = self.offset + i;
        self.array.is_valid(i).then(|| self.array.keys().value(i))
    }
}

/// Zero-copy column views of a `classification` chunk.
pub struct ClassificationColumns<'a> {
    pub effective_from: &'a [i32],
    pub code: TextColumn<'a>,
    pub name: TextColumn<'a>,
    pub sector33_code: TextColumn<'a>,
    pub sector33_name: TextColumn<'a>,
    pub market_code: TextColumn<'a>,
    pub product_category: TextColumn<'a>,
    pub scale_category: TextColumn<'a>,
    /// J-Quants `Mrgn`: "1" 信用, "2" 貸借, "3" その他.
    pub margin_code: TextColumn<'a>,
}

impl<'a> ClassificationColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        ClassificationColumns {
            effective_from: chunk.dates(1),
            code: TextColumn::new(chunk, 2),
            name: TextColumn::new(chunk, 3),
            sector33_code: TextColumn::new(chunk, 4),
            sector33_name: TextColumn::new(chunk, 5),
            market_code: TextColumn::new(chunk, 6),
            product_category: TextColumn::new(chunk, 7),
            scale_category: TextColumn::new(chunk, 8),
            margin_code: TextColumn::new(chunk, 9),
        }
    }

    /// Only `effective_from`, `code`, `product_category` and `market_code` (the columns the
    /// universe reads), without the other column handles.
    pub fn unit_rule(
        chunk: &Chunk<'a>,
    ) -> (&'a [i32], TextColumn<'a>, TextColumn<'a>, TextColumn<'a>) {
        (
            chunk.dates(1),
            TextColumn::new(chunk, 2),
            TextColumn::new(chunk, 7),
            TextColumn::new(chunk, 6),
        )
    }

    /// Only `sector33_code` and `scale_category`: the columns a restriction to industries and
    /// size categories reads beside [`ClassificationColumns::unit_rule`]'s.
    pub fn restriction_axes(chunk: &Chunk<'a>) -> (TextColumn<'a>, TextColumn<'a>) {
        (TextColumn::new(chunk, 4), TextColumn::new(chunk, 8))
    }
}

pub(crate) struct DailyValuation;

impl Relation for DailyValuation {
    const NAME: &'static str = "daily_valuation";
    const MONTHLY: bool = true;
    const DATE_COLUMN: &'static str = "session_date";
    type Key = InstrumentKey;
    /// The market capitalization in millions of yen (J-Quants `MktCap` of `equities/valuation`).
    type Row = Option<f64>;

    fn schema() -> SchemaRef {
        instrument_schema(
            Self::DATE_COLUMN,
            vec![Field::new("market_cap", DataType::Float64, true)],
        )
    }

    fn key_date(key: InstrumentKey) -> i32 {
        key.1
    }

    fn keys(batch: &RecordBatch) -> Vec<InstrumentKey> {
        instrument_keys(batch).collect()
    }

    fn to_batch(rows: &[(InstrumentKey, Option<f64>)]) -> Result<RecordBatch> {
        let mut columns = instrument_key_columns(rows);
        columns.push(Arc::new(Float64Array::from_iter(
            rows.iter().map(|(_, value)| *value),
        )));
        batch(Self::schema(), columns)
    }

    fn rows(batch: &RecordBatch) -> Vec<(InstrumentKey, Option<f64>)> {
        let values = ValuationColumns::new(&Chunk::whole(batch)).market_cap;
        instrument_keys(batch)
            .enumerate()
            .map(|(i, key)| (key, values.get(i)))
            .collect()
    }

    fn key_json(key: InstrumentKey, instruments: &[String]) -> Value {
        instrument_key_json(key, instruments, Self::DATE_COLUMN)
    }

    fn row_json(value: &Option<f64>) -> Map<String, Value> {
        let mut row = Map::new();
        row.insert("market_cap".into(), json!(value));
        row
    }
}

/// Zero-copy column views of a `daily_valuation` chunk.
pub struct ValuationColumns<'a> {
    pub session_dates: &'a [i32],
    /// Millions of yen.
    pub market_cap: NullableF64<'a>,
}

impl<'a> ValuationColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        chunk.together(&[1, 2]);
        ValuationColumns {
            session_dates: chunk.dates(1),
            market_cap: chunk.nullable_f64(2),
        }
    }
}

/// The numbers of a `fins` row, in column order: the latest results (net sales, operating
/// profit, profit attributable to owners of the parent in yen, EPS in yen per share), their
/// growth over the same period a year before, the full-year results over the last forecast
/// for that year, the latest forecast, and its revision over the forecast it replaced; then
/// the financial position (equity and total assets in yen, book value per share in yen), the
/// return on equity of the latest full-year results (profit over the equity of the same
/// statement), the dividend per share of the latest full-year results and the latest
/// dividend forecast (yen); then the dates of the quarters' results and `disclosure_row`
/// ([`FINS_SCHEDULE`], [`FINS_DISCLOSURE`]); last the cash flows of the latest full-year
/// results (from operating, investing and financing activities) and the cash and cash
/// equivalents at the end of that year, in yen ([`FINS_CASH_FLOWS`]); then what the latest
/// results' statement says of itself: the accounting standard and whether it is consolidated,
/// how many statements of the same period and year followed the first, and its disclosure
/// number ([`FINS_STATEMENT`]).
pub const FINS_NUMBERS: [&str; 34] = [
    "sales",
    "op",
    "np",
    "eps",
    "sales_yoy",
    "op_yoy",
    "np_yoy",
    "op_vs_forecast",
    "np_vs_forecast",
    "f_sales",
    "f_op",
    "f_np",
    "f_eps",
    "f_op_rev",
    "f_np_rev",
    "eq",
    "ta",
    "bps",
    "roe",
    "div",
    "f_div",
    "sched_1q",
    "sched_2q",
    "sched_3q",
    "sched_fy",
    "disclosure_row",
    "cfo",
    "cfi",
    "cff",
    "cash_eq",
    "accounting_standard",
    "consolidated",
    "restated",
    "statement_no",
];

/// How many [`FINS_NUMBERS`] a `fins` row has.
pub const FINS_COUNT: usize = FINS_NUMBERS.len();

/// The position in [`FINS_NUMBERS`] of `sched_1q`, then `sched_2q`, `sched_3q` and `sched_fy`:
/// the date (days since the epoch) that the company last announced for the results of each
/// fiscal quarter, as known at the row's session (docs/spec/data.md §4.12). `None`: none is
/// known, or the company stated it as undecided.
pub const FINS_SCHEDULE: usize = 21;

/// How many fiscal quarters a `fins` row holds a scheduled date for.
pub const FINS_QUARTERS: usize = 4;

/// The position in [`FINS_NUMBERS`] of `disclosure_row`: 1 when a financial disclosure takes
/// effect at the row's session, 0 when the row is there only for a schedule that changed.
pub const FINS_DISCLOSURE: usize = FINS_SCHEDULE + FINS_QUARTERS;

/// The position in [`FINS_NUMBERS`] of `cfo`, then `cfi`, `cff` and `cash_eq`: the cash flows
/// that the latest full-year results state (docs/spec/data.md §4.10). `None`: no full-year
/// results yet, they state none, or the row comes from before the columns
/// (`quantsdig refetch-fins` fills those).
pub const FINS_CASH_FLOWS: usize = FINS_DISCLOSURE + 1;

/// How many numbers [`FINS_CASH_FLOWS`] begins.
pub const FINS_CASH_FLOW_COUNT: usize = 4;

/// The position in [`FINS_NUMBERS`] of `accounting_standard`, then `consolidated`, `restated`
/// and `statement_no`: what the statement of the latest results (the 決算短信 that gave
/// `period` and `fy_end`) says of itself (docs/spec/data.md §4.10).
/// - `accounting_standard`: from its `DocType`, 1 `JP`, 2 `US`, 3 `JMIS`, 4 `IFRS`,
///   5 `Foreign`, 6 `REIT`.
/// - `consolidated`: 1 `Consolidated`, 0 `NonConsolidated`.
/// - `restated`: how many statements of the same period and fiscal year came after the first
///   one (0: the first); the later `DiscNo` is the later statement.
/// - `statement_no`: the `DiscNo` of that statement (14 digits, exact as a number).
///
/// `None`: no results yet, a `DocType` that does not say, or the row comes from before the
/// columns (`quantsdig refetch-fins` fills those).
pub const FINS_STATEMENT: usize = FINS_CASH_FLOWS + FINS_CASH_FLOW_COUNT;

/// The accounting standards of [`FINS_STATEMENT`], by the code `accounting_standard` takes
/// (1 for the first).
pub const FINS_STANDARDS: [&str; 6] = ["JP", "US", "JMIS", "IFRS", "Foreign", "REIT"];

/// One `fins` row: what an instrument's disclosures (J-Quants `fins/summary`) tell from its
/// session on (docs/spec/data.md §4.10). `period` and `fy_end` are those of the latest results
/// (`None` before any), `forecast_fy_end` the fiscal year of the latest forecast; `numbers`
/// are [`FINS_NUMBERS`].
#[derive(Clone, PartialEq, Debug)]
pub struct FinsRow {
    pub period: Option<String>,
    pub fy_end: Option<i32>,
    pub forecast_fy_end: Option<i32>,
    pub numbers: [Option<f64>; FINS_COUNT],
}

impl Default for FinsRow {
    /// A row that tells nothing (an array of more than 32 has no derived default).
    fn default() -> Self {
        FinsRow {
            period: None,
            fy_end: None,
            forecast_fy_end: None,
            numbers: [None; FINS_COUNT],
        }
    }
}

pub(crate) struct Fins;

/// The numbers of a `fins` row in format 4: [`FINS_NUMBERS`] up to `f_np_rev`.
const FINS_V4_COUNT: usize = 15;

/// The numbers of a `fins` row in format 5: [`FINS_NUMBERS`] up to `f_div`.
const FINS_V5_COUNT: usize = 21;

/// The numbers of a `fins` row in formats 6 to 10: [`FINS_NUMBERS`] up to `disclosure_row`.
const FINS_V6_COUNT: usize = FINS_CASH_FLOWS;

/// The numbers of a `fins` row in formats 11 and 12: [`FINS_NUMBERS`] up to `cash_eq`.
const FINS_V11_COUNT: usize = FINS_STATEMENT;

impl Fins {
    /// The layout of a `fins` segment of format `format` (4: before the financial position and
    /// dividends; 5: before the quarters' dates; 6 to 10: before the cash flows; 11 and 12:
    /// before the statement's own columns), which an upgrade reads.
    pub(crate) fn legacy_schema(format: u32) -> SchemaRef {
        let count = Self::legacy_count(format);
        let mut fields = vec![
            Field::new("period", dictionary_type(), true),
            Field::new("fy_end", DataType::Date32, true),
            Field::new("forecast_fy_end", DataType::Date32, true),
        ];
        fields.extend(
            FINS_NUMBERS[..count]
                .iter()
                .map(|name| Field::new(*name, DataType::Float64, true)),
        );
        instrument_schema(Self::DATE_COLUMN, fields)
    }

    fn legacy_count(format: u32) -> usize {
        if format >= 11 {
            FINS_V11_COUNT
        } else if format >= 6 {
            FINS_V6_COUNT
        } else if format >= 5 {
            FINS_V5_COUNT
        } else {
            FINS_V4_COUNT
        }
    }

    /// The rows of a segment of format `format`; the columns it lacks are unknown (`None`),
    /// and every row of a format before `disclosure_row` is a disclosure's.
    pub(crate) fn legacy_rows(batch: &RecordBatch, format: u32) -> Vec<(InstrumentKey, FinsRow)> {
        let count = Self::legacy_count(format);
        let chunk = Chunk::whole(batch);
        let period = TextColumn::new(&chunk, 2);
        let date = |column: usize| batch.column(column).as_primitive::<Date32Type>();
        let (fy_end, forecast_fy_end) = (date(3), date(4));
        let numbers: Vec<NullableF64> = (0..count).map(|k| chunk.nullable_f64(5 + k)).collect();
        instrument_keys(batch)
            .enumerate()
            .map(|(i, key)| {
                let mut row = FinsRow {
                    period: period.get(i).map(str::to_owned),
                    fy_end: fy_end.is_valid(i).then(|| fy_end.value(i)),
                    forecast_fy_end: forecast_fy_end
                        .is_valid(i)
                        .then(|| forecast_fy_end.value(i)),
                    ..FinsRow::default()
                };
                for (k, column) in numbers.iter().enumerate() {
                    row.numbers[k] = column.get(i);
                }
                if count <= FINS_DISCLOSURE {
                    row.numbers[FINS_DISCLOSURE] = Some(1.0);
                }
                (key, row)
            })
            .collect()
    }
}

impl Relation for Fins {
    const NAME: &'static str = "fins";
    const MONTHLY: bool = true;
    const DATE_COLUMN: &'static str = "session_date";
    type Key = InstrumentKey;
    type Row = FinsRow;

    fn schema() -> SchemaRef {
        let mut fields = vec![
            Field::new("period", dictionary_type(), true),
            Field::new("fy_end", DataType::Date32, true),
            Field::new("forecast_fy_end", DataType::Date32, true),
        ];
        fields.extend(
            FINS_NUMBERS
                .iter()
                .map(|name| Field::new(*name, DataType::Float64, true)),
        );
        instrument_schema(Self::DATE_COLUMN, fields)
    }

    fn key_date(key: InstrumentKey) -> i32 {
        key.1
    }

    fn keys(batch: &RecordBatch) -> Vec<InstrumentKey> {
        instrument_keys(batch).collect()
    }

    fn to_batch(rows: &[(InstrumentKey, FinsRow)]) -> Result<RecordBatch> {
        let mut columns = instrument_key_columns(rows);
        let period: DictionaryArray<Int32Type> =
            rows.iter().map(|(_, row)| row.period.as_deref()).collect();
        columns.push(Arc::new(period));
        columns.push(Arc::new(Date32Array::from_iter(
            rows.iter().map(|(_, row)| row.fy_end),
        )));
        columns.push(Arc::new(Date32Array::from_iter(
            rows.iter().map(|(_, row)| row.forecast_fy_end),
        )));
        for i in 0..FINS_NUMBERS.len() {
            columns.push(Arc::new(Float64Array::from_iter(
                rows.iter().map(|(_, row)| row.numbers[i]),
            )));
        }
        batch(Self::schema(), columns)
    }

    fn rows(batch: &RecordBatch) -> Vec<(InstrumentKey, FinsRow)> {
        let columns = FinsColumns::new(&Chunk::whole(batch));
        instrument_keys(batch)
            .enumerate()
            .map(|(i, key)| (key, columns.row(i)))
            .collect()
    }

    fn key_json(key: InstrumentKey, instruments: &[String]) -> Value {
        instrument_key_json(key, instruments, Self::DATE_COLUMN)
    }

    fn row_json(row: &FinsRow) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("period".into(), json!(row.period));
        map.insert("fy_end".into(), json!(row.fy_end.map(Date)));
        map.insert(
            "forecast_fy_end".into(),
            json!(row.forecast_fy_end.map(Date)),
        );
        for (name, value) in FINS_NUMBERS.iter().zip(row.numbers) {
            map.insert((*name).into(), json!(value));
        }
        map
    }
}

/// Zero-copy column views of a `fins` chunk.
pub struct FinsColumns<'a> {
    pub session_dates: &'a [i32],
    pub period: TextColumn<'a>,
    fy_end: &'a Date32Array,
    forecast_fy_end: &'a Date32Array,
    offset: usize,
    /// [`FINS_NUMBERS`].
    pub numbers: [NullableF64<'a>; FINS_COUNT],
}

impl<'a> FinsColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        let date = |i: usize| chunk.segment.column(i).as_primitive::<Date32Type>();
        FinsColumns {
            session_dates: chunk.dates(1),
            period: TextColumn::new(chunk, 2),
            fy_end: date(3),
            forecast_fy_end: date(4),
            offset: chunk.start,
            numbers: std::array::from_fn(|k| chunk.nullable_f64(5 + k)),
        }
    }

    /// Row `i` (from the chunk's first row) as a [`FinsRow`].
    pub fn row(&self, i: usize) -> FinsRow {
        let date = |array: &Date32Array| {
            let i = self.offset + i;
            array.is_valid(i).then(|| array.value(i))
        };
        FinsRow {
            period: self.period.get(i).map(str::to_owned),
            fy_end: date(self.fy_end),
            forecast_fy_end: date(self.forecast_fy_end),
            numbers: std::array::from_fn(|k| self.numbers[k].get(i)),
        }
    }
}

/// Zero-copy column views of a `calendar` chunk.
pub struct CalendarColumns<'a> {
    pub session_dates: &'a [i32],
    pub division: &'a [u8],
}

impl<'a> CalendarColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        CalendarColumns {
            session_dates: chunk.dates(0),
            division: &chunk.segment.column(1).as_primitive::<UInt8Type>().values()[chunk.rows()],
        }
    }
}

/// Zero-copy column views of a `fx_usdjpy` chunk.
pub struct FxColumns<'a> {
    pub dates: &'a [i32],
    pub value: NullableF64<'a>,
}

impl<'a> FxColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        FxColumns {
            dates: chunk.dates(0),
            value: chunk.nullable_f64(1),
        }
    }
}

fn date_key_json(key: i32, date_column: &str) -> Value {
    json!({ date_column: Date(key) })
}

fn date_keys(batch: &RecordBatch) -> &[i32] {
    batch.column(0).as_primitive::<Date32Type>().values()
}

/// Zero-copy column views of an `index_topix` chunk.
pub struct TopixColumns<'a> {
    pub session_dates: &'a [i32],
    pub open: NullableF64<'a>,
    pub high: NullableF64<'a>,
    pub low: NullableF64<'a>,
    pub close: NullableF64<'a>,
}

impl<'a> TopixColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        TopixColumns {
            session_dates: chunk.dates(0),
            open: chunk.nullable_f64(1),
            high: chunk.nullable_f64(2),
            low: chunk.nullable_f64(3),
            close: chunk.nullable_f64(4),
        }
    }
}

pub(crate) struct IndexTopix;

const TOPIX_PRICES: [&str; 4] = ["open", "high", "low", "close"];

impl Relation for IndexTopix {
    const NAME: &'static str = "index_topix";
    const DATE_COLUMN: &'static str = "session_date";
    type Key = i32;
    type Row = [Option<f64>; 4];

    fn schema() -> SchemaRef {
        let mut fields = vec![Field::new(Self::DATE_COLUMN, DataType::Date32, false)];
        fields.extend(
            TOPIX_PRICES
                .iter()
                .map(|name| Field::new(*name, DataType::Float64, true)),
        );
        Arc::new(Schema::new(fields))
    }

    fn key_date(key: i32) -> i32 {
        key
    }

    fn keys(batch: &RecordBatch) -> Vec<i32> {
        date_keys(batch).to_vec()
    }

    fn to_batch(rows: &[(i32, [Option<f64>; 4])]) -> Result<RecordBatch> {
        let mut columns: Vec<ArrayRef> = vec![Arc::new(Date32Array::from_iter_values(
            rows.iter().map(|(d, _)| *d),
        ))];
        for i in 0..TOPIX_PRICES.len() {
            columns.push(Arc::new(Float64Array::from_iter(
                rows.iter().map(|(_, prices)| prices[i]),
            )));
        }
        batch(Self::schema(), columns)
    }

    fn rows(batch: &RecordBatch) -> Vec<(i32, [Option<f64>; 4])> {
        let columns = TopixColumns::new(&Chunk::whole(batch));
        columns
            .session_dates
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let prices = [
                    columns.open.get(i),
                    columns.high.get(i),
                    columns.low.get(i),
                    columns.close.get(i),
                ];
                (*d, prices)
            })
            .collect()
    }

    fn key_json(key: i32, _: &[String]) -> Value {
        date_key_json(key, Self::DATE_COLUMN)
    }

    fn row_json(prices: &[Option<f64>; 4]) -> Map<String, Value> {
        TOPIX_PRICES
            .iter()
            .zip(prices)
            .map(|(name, value)| ((*name).to_owned(), json!(value)))
            .collect()
    }
}

pub(crate) struct Calendar;

impl Relation for Calendar {
    const NAME: &'static str = "calendar";
    const DATE_COLUMN: &'static str = "session_date";
    type Key = i32;
    type Row = u8;

    fn schema() -> SchemaRef {
        Arc::new(Schema::new(vec![
            Field::new(Self::DATE_COLUMN, DataType::Date32, false),
            Field::new("division", DataType::UInt8, false),
        ]))
    }

    fn key_date(key: i32) -> i32 {
        key
    }

    fn keys(batch: &RecordBatch) -> Vec<i32> {
        date_keys(batch).to_vec()
    }

    fn to_batch(rows: &[(i32, u8)]) -> Result<RecordBatch> {
        batch(
            Self::schema(),
            vec![
                Arc::new(Date32Array::from_iter_values(rows.iter().map(|(d, _)| *d))),
                Arc::new(UInt8Array::from_iter_values(rows.iter().map(|(_, v)| *v))),
            ],
        )
    }

    fn rows(batch: &RecordBatch) -> Vec<(i32, u8)> {
        let divisions = batch.column(1).as_primitive::<UInt8Type>().values();
        date_keys(batch)
            .iter()
            .copied()
            .zip(divisions.iter().copied())
            .collect()
    }

    fn key_json(key: i32, _: &[String]) -> Value {
        date_key_json(key, Self::DATE_COLUMN)
    }

    fn row_json(division: &u8) -> Map<String, Value> {
        let mut row = Map::new();
        row.insert("division".into(), json!(division));
        row
    }
}

pub(crate) struct FxUsdjpy;

impl Relation for FxUsdjpy {
    const NAME: &'static str = "fx_usdjpy";
    const DATE_COLUMN: &'static str = "date";
    type Key = i32;
    type Row = Option<f64>;

    fn schema() -> SchemaRef {
        Arc::new(Schema::new(vec![
            Field::new(Self::DATE_COLUMN, DataType::Date32, false),
            Field::new("value", DataType::Float64, true),
        ]))
    }

    fn key_date(key: i32) -> i32 {
        key
    }

    fn keys(batch: &RecordBatch) -> Vec<i32> {
        date_keys(batch).to_vec()
    }

    fn to_batch(rows: &[(i32, Option<f64>)]) -> Result<RecordBatch> {
        batch(
            Self::schema(),
            vec![
                Arc::new(Date32Array::from_iter_values(rows.iter().map(|(d, _)| *d))),
                Arc::new(Float64Array::from_iter(rows.iter().map(|(_, v)| *v))),
            ],
        )
    }

    fn rows(batch: &RecordBatch) -> Vec<(i32, Option<f64>)> {
        let values = batch.column(1).as_primitive::<Float64Type>();
        date_keys(batch)
            .iter()
            .enumerate()
            .map(|(i, d)| (*d, optional_f64(values, i)))
            .collect()
    }

    fn key_json(key: i32, _: &[String]) -> Value {
        date_key_json(key, Self::DATE_COLUMN)
    }

    fn row_json(value: &Option<f64>) -> Map<String, Value> {
        let mut row = Map::new();
        row.insert("value".into(), json!(value));
        row
    }
}

/// A currency pair a provider declared and the Data Plane registered (the prototype of
/// 旧Issue 2223): what a code of `fx_bar_m1` from [`FX_FIRST_REGISTERED_CODE`] up means.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FxInstrument {
    pub provider: String,
    pub key: String,
    pub display: String,
    pub base: String,
    pub quote: String,
    pub price_digits: u32,
    pub tick: String,
    pub pip: String,
    pub synthetic: bool,
}

/// The first code a registered pair gets: the codes below it are the table [`FX_PAIRS`].
pub const FX_FIRST_REGISTERED_CODE: u32 = FX_PAIRS.len() as u32;

/// `fx_instrument`: the registry of the pairs providers declared, one row per (provider, key),
/// keyed by the day registered and the code. Append only.
pub(crate) struct FxInstrumentRegistry;

impl Relation for FxInstrumentRegistry {
    const NAME: &'static str = "fx_instrument";
    const DATE_COLUMN: &'static str = "registered_on";
    type Key = (i32, u32);
    type Row = FxInstrument;

    fn schema() -> SchemaRef {
        let text = |name: &str| Field::new(name, DataType::Utf8, false);
        Arc::new(Schema::new(vec![
            Field::new(Self::DATE_COLUMN, DataType::Date32, false),
            Field::new("code", DataType::UInt32, false),
            text("provider"),
            text("key"),
            text("display"),
            text("base"),
            text("quote"),
            Field::new("price_digits", DataType::UInt32, false),
            text("tick"),
            text("pip"),
            Field::new("synthetic", DataType::Boolean, false),
        ]))
    }

    fn key_date((day, _): (i32, u32)) -> i32 {
        day
    }

    fn keys(batch: &RecordBatch) -> Vec<(i32, u32)> {
        let codes = batch.column(1).as_primitive::<UInt32Type>().values();
        date_keys(batch)
            .iter()
            .copied()
            .zip(codes.iter().copied())
            .collect()
    }

    fn to_batch(rows: &[((i32, u32), FxInstrument)]) -> Result<RecordBatch> {
        let text = |value: fn(&FxInstrument) -> &str| -> ArrayRef {
            Arc::new(StringArray::from_iter_values(
                rows.iter().map(|(_, row)| value(row)),
            ))
        };
        batch(
            Self::schema(),
            vec![
                Arc::new(Date32Array::from_iter_values(
                    rows.iter().map(|((d, _), _)| *d),
                )),
                Arc::new(UInt32Array::from_iter_values(
                    rows.iter().map(|((_, c), _)| *c),
                )),
                text(|r| &r.provider),
                text(|r| &r.key),
                text(|r| &r.display),
                text(|r| &r.base),
                text(|r| &r.quote),
                Arc::new(UInt32Array::from_iter_values(
                    rows.iter().map(|(_, r)| r.price_digits),
                )),
                text(|r| &r.tick),
                text(|r| &r.pip),
                Arc::new(BooleanArray::from_iter(
                    rows.iter().map(|(_, r)| Some(r.synthetic)),
                )),
            ],
        )
    }

    fn rows(batch: &RecordBatch) -> Vec<((i32, u32), FxInstrument)> {
        let text = |c: usize, i: usize| batch.column(c).as_string::<i32>().value(i).to_owned();
        let digits = batch.column(7).as_primitive::<UInt32Type>();
        let synthetic = batch.column(10).as_boolean();
        Self::keys(batch)
            .into_iter()
            .enumerate()
            .map(|(i, key)| {
                let row = FxInstrument {
                    provider: text(2, i),
                    key: text(3, i),
                    display: text(4, i),
                    base: text(5, i),
                    quote: text(6, i),
                    price_digits: digits.value(i),
                    tick: text(8, i),
                    pip: text(9, i),
                    synthetic: synthetic.value(i),
                };
                (key, row)
            })
            .collect()
    }

    fn key_json((day, code): (i32, u32), _: &[String]) -> Value {
        json!({ "code": code, Self::DATE_COLUMN: day })
    }

    fn row_json(row: &FxInstrument) -> Map<String, Value> {
        let mut out = Map::new();
        out.insert("provider".into(), json!(row.provider));
        out.insert("key".into(), json!(row.key));
        out.insert("display".into(), json!(row.display));
        out.insert("synthetic".into(), json!(row.synthetic));
        out
    }
}

/// The currency pairs of `fx_bar_m1` by their code (the position here), written as the
/// source names them (`BASE_QUOTE`, ISO 4217 codes). Append only: a code is never moved or used again, because the stored
/// rows hold it.
pub const FX_PAIRS: [&str; 15] = [
    "USD_JPY",
    "EUR_JPY",
    "GBP_JPY",
    "AUD_JPY",
    "NZD_JPY",
    "CAD_JPY",
    "CHF_JPY",
    "EUR_USD",
    "GBP_USD",
    "AUD_USD",
    "NZD_USD",
    "USD_CAD",
    "USD_CHF",
    "EUR_GBP",
    FX_SYNTHETIC_PAIR,
];

/// The made-up pair whose values are invented (the user, 2026-12-19: the synthetic rates as a
/// pair of their own beside the real ones, shown as `DIG/JPY`). XTS is the code ISO 4217
/// keeps for testing, so no real currency has it. No source of a real market gives it, and
/// its rows are written only in the place of the synthetic rates, never in a data root's own
/// Data Plane.
pub const FX_SYNTHETIC_PAIR: &str = "XTS_JPY";

/// The directory, under a data root, of all that is kept of [`FX_SYNTHETIC_PAIR`] (its bars,
/// its bindings, its account of the made-up venue): a data root of its own inside the data
/// root, removed with the pair.
pub const FX_SYNTHETIC_PLACE: &str = "synth-fx";

/// The pairs of [`FX_PAIRS`] a real market has: all but [`FX_SYNTHETIC_PAIR`], in the same
/// order. What a door that reads or takes a real market's pairs goes by.
pub const FX_REAL_PAIRS: [&str; 14] = {
    let mut real = [""; 14];
    let mut n = 0;
    while n < real.len() {
        real[n] = FX_PAIRS[n];
        n += 1;
    }
    real
};

/// The size of one pip of a pair of [`FX_PAIRS`] in its price: 0.01 when the quote currency
/// is the yen, 0.0001 otherwise (the market's convention; a display unit, no price is
/// rounded to it).
pub fn fx_pip_size(pair: &str) -> f64 {
    if pair.ends_with("_JPY") { 0.01 } else { 0.0001 }
}

/// One minute in the unit of `fx_bar_m1.open_time` (microseconds).
pub const FX_MINUTE_MICROS: i64 = 60_000_000;

const DAY_MICROS: i64 = 86_400_000_000;

/// The pair of [`FX_PAIRS`] an input of an expression is named for: the pair's name in small
/// letters without the line (`eurusd` is `EUR_USD`).
pub fn fx_pair_of_input(name: &str) -> Option<&'static str> {
    FX_REAL_PAIRS.into_iter().find(|pair| {
        name.len() == pair.len() - 1
            && name.bytes().eq(pair
                .bytes()
                .filter(|b| *b != b'_')
                .map(|b| b.to_ascii_lowercase()))
    })
}

/// The code of a pair of [`FX_PAIRS`].
pub fn fx_pair_code(pair: &str) -> Option<u32> {
    (0..)
        .zip(FX_PAIRS)
        .find_map(|(code, name)| (name == pair).then_some(code))
}

/// One 1-minute bar of a currency pair as the source states it: the minute that begins at
/// `open_time` (UTC, microseconds since 1970-01-01), with the four prices of the BID side
/// and of the ASK side (open, high, low, close).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FxBar {
    pub open_time: i64,
    pub bid: [f64; 4],
    pub ask: [f64; 4],
}

/// `fx_bar_m1` (docs/spec/data.md §4.13): the 1-minute bars of the currency pairs, keyed by
/// the pair and the minute's first instant, one segment per UTC calendar month in
/// `(pair, open_time)` order. A minute without a quote has no row; a row always has both
/// sides.
pub(crate) struct FxBarM1;

/// The value columns of `fx_bar_m1` after `pair` and `open_time`, in the order of
/// [`FxBar::bid`] then [`FxBar::ask`].
const FX_BAR_VALUES: [&str; 8] = [
    "bid_open",
    "bid_high",
    "bid_low",
    "bid_close",
    "ask_open",
    "ask_high",
    "ask_low",
    "ask_close",
];

impl FxBarM1 {
    const TIME_COLUMN: usize = 1;

    fn times(batch: &RecordBatch) -> &[i64] {
        batch
            .column(Self::TIME_COLUMN)
            .as_primitive::<TimestampMicrosecondType>()
            .values()
    }

    fn pairs(batch: &RecordBatch) -> &[u32] {
        batch.column(0).as_primitive::<UInt32Type>().values()
    }

    /// The UTC day of an instant.
    pub(crate) fn day(open_time: i64) -> i32 {
        open_time.div_euclid(DAY_MICROS) as i32
    }
}

impl Relation for FxBarM1 {
    const NAME: &'static str = "fx_bar_m1";
    /// The key holds an instant; a segment's dates are the UTC days of `open_time`.
    const DATE_COLUMN: &'static str = "open_time";
    const MONTHLY: bool = true;
    type Key = (u32, i64);
    type Row = [f64; 8];

    fn schema() -> SchemaRef {
        let mut fields = vec![
            Field::new("pair", DataType::UInt32, false),
            Field::new(
                Self::DATE_COLUMN,
                DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())),
                false,
            ),
        ];
        fields.extend(
            FX_BAR_VALUES
                .iter()
                .map(|name| Field::new(*name, DataType::Float64, false)),
        );
        Arc::new(Schema::new(fields))
    }

    fn key_date((_, open_time): (u32, i64)) -> i32 {
        Self::day(open_time)
    }

    fn segment_dates(batch: &RecordBatch) -> Cow<'_, [i32]> {
        Cow::Owned(Self::times(batch).iter().map(|t| Self::day(*t)).collect())
    }

    fn keys(batch: &RecordBatch) -> Vec<(u32, i64)> {
        Self::pairs(batch)
            .iter()
            .copied()
            .zip(Self::times(batch).iter().copied())
            .collect()
    }

    fn to_batch(rows: &[((u32, i64), [f64; 8])]) -> Result<RecordBatch> {
        let mut columns: Vec<ArrayRef> = vec![
            Arc::new(UInt32Array::from_iter_values(
                rows.iter().map(|((pair, _), _)| *pair),
            )),
            Arc::new(
                TimestampMicrosecondArray::from_iter_values(rows.iter().map(|((_, t), _)| *t))
                    .with_timezone("UTC"),
            ),
        ];
        for value in 0..FX_BAR_VALUES.len() {
            columns.push(Arc::new(Float64Array::from_iter_values(
                rows.iter().map(|(_, row)| row[value]),
            )));
        }
        batch(Self::schema(), columns)
    }

    fn rows(batch: &RecordBatch) -> Vec<((u32, i64), [f64; 8])> {
        let values: [&[f64]; 8] = std::array::from_fn(|value| {
            batch
                .column(2 + value)
                .as_primitive::<Float64Type>()
                .values()
                .as_ref()
        });
        Self::keys(batch)
            .into_iter()
            .enumerate()
            .map(|(i, key)| (key, values.map(|column| column[i])))
            .collect()
    }

    fn key_json((pair, open_time): (u32, i64), _: &[String]) -> Value {
        json!({ "pair": FX_PAIRS.get(pair as usize), Self::DATE_COLUMN: open_time })
    }

    fn row_json(row: &[f64; 8]) -> Map<String, Value> {
        FX_BAR_VALUES
            .iter()
            .zip(row)
            .map(|(name, value)| ((*name).to_owned(), json!(value)))
            .collect()
    }
}

/// Zero-copy column views of a `fx_bar_m1` chunk: one pair's rows in time order.
pub struct FxBarColumns<'a> {
    /// The first instant of each minute (UTC, microseconds since 1970-01-01).
    pub open_times: &'a [i64],
    /// Open, high, low and close of the BID side.
    pub bid: [&'a [f64]; 4],
    /// Open, high, low and close of the ASK side.
    pub ask: [&'a [f64]; 4],
}

impl<'a> FxBarColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        FxBarColumns {
            open_times: &FxBarM1::times(chunk.segment.batch())[chunk.rows()],
            bid: std::array::from_fn(|value| chunk.f64s(2 + value)),
            ask: std::array::from_fn(|value| chunk.f64s(6 + value)),
        }
    }
}

/// The `pair` column of a segment of `fx_bar_m1` (sorted).
pub(crate) fn fx_bar_pairs(segment: &Segment) -> &[u32] {
    FxBarM1::pairs(segment.batch())
}

/// The rows of `pair` with `from <= open_time < to` in one segment of `fx_bar_m1`.
pub(crate) fn fx_bar_rows(segment: &Segment, pair: u32, from: i64, to: i64) -> Chunk<'_> {
    let batch = segment.batch();
    let pairs = FxBarM1::pairs(batch);
    let first = pairs.partition_point(|p| *p < pair);
    let end = pairs.partition_point(|p| *p <= pair);
    let times = &FxBarM1::times(batch)[first..end];
    let lo = times.partition_point(|t| *t < from);
    let hi = times.partition_point(|t| *t < to);
    Chunk::new(segment, first + lo, hi.saturating_sub(lo))
}

/// The crypto assets of `crypto_bar_m1` by their code (the position here), written as the
/// source names them (the leveraged ones are `BASE_QUOTE`). Append only: a code is never
/// moved or used again, because the stored rows hold it.
pub const CRYPTO_SYMBOLS: [&str; 3] = ["BTC_JPY", "ETH_JPY", "XRP_JPY"];

/// The code of a symbol of [`CRYPTO_SYMBOLS`].
pub fn crypto_symbol_code(symbol: &str) -> Option<u32> {
    (0..)
        .zip(CRYPTO_SYMBOLS)
        .find_map(|(code, name)| (name == symbol).then_some(code))
}

/// One 1-minute bar of a crypto asset as the source states it: the minute that begins at
/// `open_time` (UTC, microseconds since 1970-01-01), with the four prices of its trades
/// (open, high, low, close) and the amount traded in it. The source states no BID or ASK of
/// the minute.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CryptoBar {
    pub open_time: i64,
    pub prices: [f64; 4],
    pub volume: f64,
}

/// `crypto_bar_m1` (docs/spec/data.md §4.19): the 1-minute bars of the crypto assets, keyed
/// by the symbol and the minute's first instant, one segment per UTC calendar month in
/// `(symbol, open_time)` order. A minute the source has no bar of has no row.
pub(crate) struct CryptoBarM1;

/// The value columns of `crypto_bar_m1` after `symbol` and `open_time`: the prices of
/// [`CryptoBar::prices`], then [`CryptoBar::volume`].
const CRYPTO_BAR_VALUES: [&str; 5] = ["open", "high", "low", "close", "volume"];

impl CryptoBarM1 {
    fn times(batch: &RecordBatch) -> &[i64] {
        batch
            .column(1)
            .as_primitive::<TimestampMicrosecondType>()
            .values()
    }

    fn symbols(batch: &RecordBatch) -> &[u32] {
        batch.column(0).as_primitive::<UInt32Type>().values()
    }
}

impl Relation for CryptoBarM1 {
    const NAME: &'static str = "crypto_bar_m1";
    /// The key holds an instant; a segment's dates are the UTC days of `open_time`.
    const DATE_COLUMN: &'static str = "open_time";
    const MONTHLY: bool = true;
    type Key = (u32, i64);
    type Row = [f64; 5];

    fn schema() -> SchemaRef {
        let mut fields = vec![
            Field::new("symbol", DataType::UInt32, false),
            Field::new(
                Self::DATE_COLUMN,
                DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into())),
                false,
            ),
        ];
        fields.extend(
            CRYPTO_BAR_VALUES
                .iter()
                .map(|name| Field::new(*name, DataType::Float64, false)),
        );
        Arc::new(Schema::new(fields))
    }

    fn key_date((_, open_time): (u32, i64)) -> i32 {
        FxBarM1::day(open_time)
    }

    fn segment_dates(batch: &RecordBatch) -> Cow<'_, [i32]> {
        Cow::Owned(
            Self::times(batch)
                .iter()
                .map(|t| FxBarM1::day(*t))
                .collect(),
        )
    }

    fn keys(batch: &RecordBatch) -> Vec<(u32, i64)> {
        Self::symbols(batch)
            .iter()
            .copied()
            .zip(Self::times(batch).iter().copied())
            .collect()
    }

    fn to_batch(rows: &[((u32, i64), [f64; 5])]) -> Result<RecordBatch> {
        let mut columns: Vec<ArrayRef> = vec![
            Arc::new(UInt32Array::from_iter_values(
                rows.iter().map(|((symbol, _), _)| *symbol),
            )),
            Arc::new(
                TimestampMicrosecondArray::from_iter_values(rows.iter().map(|((_, t), _)| *t))
                    .with_timezone("UTC"),
            ),
        ];
        for value in 0..CRYPTO_BAR_VALUES.len() {
            columns.push(Arc::new(Float64Array::from_iter_values(
                rows.iter().map(|(_, row)| row[value]),
            )));
        }
        batch(Self::schema(), columns)
    }

    fn rows(batch: &RecordBatch) -> Vec<((u32, i64), [f64; 5])> {
        let values: [&[f64]; 5] = std::array::from_fn(|value| {
            batch
                .column(2 + value)
                .as_primitive::<Float64Type>()
                .values()
                .as_ref()
        });
        Self::keys(batch)
            .into_iter()
            .enumerate()
            .map(|(i, key)| (key, values.map(|column| column[i])))
            .collect()
    }

    fn key_json((symbol, open_time): (u32, i64), _: &[String]) -> Value {
        json!({ "symbol": CRYPTO_SYMBOLS.get(symbol as usize), Self::DATE_COLUMN: open_time })
    }

    fn row_json(row: &[f64; 5]) -> Map<String, Value> {
        CRYPTO_BAR_VALUES
            .iter()
            .zip(row)
            .map(|(name, value)| ((*name).to_owned(), json!(value)))
            .collect()
    }
}

/// Zero-copy column views of a `crypto_bar_m1` chunk: one symbol's rows in time order.
pub struct CryptoBarColumns<'a> {
    /// The first instant of each minute (UTC, microseconds since 1970-01-01).
    pub open_times: &'a [i64],
    /// Open, high, low and close of the minute's trades.
    pub prices: [&'a [f64]; 4],
    /// The amount traded in the minute.
    pub volume: &'a [f64],
}

impl<'a> CryptoBarColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        CryptoBarColumns {
            open_times: &CryptoBarM1::times(chunk.segment.batch())[chunk.rows()],
            prices: std::array::from_fn(|value| chunk.f64s(2 + value)),
            volume: chunk.f64s(6),
        }
    }
}

/// The rows of `symbol` with `from <= open_time < to` in one segment of `crypto_bar_m1`.
pub(crate) fn crypto_bar_rows(segment: &Segment, symbol: u32, from: i64, to: i64) -> Chunk<'_> {
    let batch = segment.batch();
    let symbols = CryptoBarM1::symbols(batch);
    let first = symbols.partition_point(|s| *s < symbol);
    let end = symbols.partition_point(|s| *s <= symbol);
    let times = &CryptoBarM1::times(batch)[first..end];
    let lo = times.partition_point(|t| *t < from);
    let hi = times.partition_point(|t| *t < to);
    Chunk::new(segment, first + lo, hi.saturating_sub(lo))
}

/// One stated fact about a delisting, from the day it is usable in a decision
/// (`usable_from`, the key date) on (docs/spec/data.md §4.11).
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct DelistingRow {
    /// The delisting day (null while only a supervision designation is known).
    pub delisting_date: Option<i32>,
    /// The day the delisting was decided; null when the source does not say (a delisting
    /// read from a list only).
    pub announced_on: Option<i32>,
    /// [`ANNOUNCED_UNKNOWN`] or [`ANNOUNCED_DATE`].
    pub announced_precision: u8,
    /// [`SOURCE_SUPERVISION`], [`SOURCE_DELISTED`] or [`SOURCE_DELISTED_ARCHIVE`].
    pub source: u8,
    /// [`STATUS_ACTIVE`] or [`STATUS_CANCELLED`].
    pub status: u8,
    pub reason: Option<String>,
}

pub const ANNOUNCED_UNKNOWN: u8 = 0;
pub const ANNOUNCED_DATE: u8 = 1;
pub const SOURCE_SUPERVISION: u8 = 0;
pub const SOURCE_DELISTED: u8 = 1;
pub const SOURCE_DELISTED_ARCHIVE: u8 = 2;
pub const STATUS_ACTIVE: u8 = 0;
pub const STATUS_CANCELLED: u8 = 1;

pub(crate) struct DelistingNotices;

impl Relation for DelistingNotices {
    const NAME: &'static str = "delisting_notices";
    const MONTHLY: bool = true;
    const DATE_COLUMN: &'static str = "usable_from";
    type Key = InstrumentKey;
    type Row = DelistingRow;

    fn schema() -> SchemaRef {
        instrument_schema(
            Self::DATE_COLUMN,
            vec![
                Field::new("delisting_date", DataType::Date32, true),
                Field::new("announced_on", DataType::Date32, true),
                Field::new("announced_precision", DataType::UInt8, false),
                Field::new("source", DataType::UInt8, false),
                Field::new("status", DataType::UInt8, false),
                Field::new("reason", dictionary_type(), true),
            ],
        )
    }

    fn key_date(key: InstrumentKey) -> i32 {
        key.1
    }

    fn keys(batch: &RecordBatch) -> Vec<InstrumentKey> {
        instrument_keys(batch).collect()
    }

    fn to_batch(rows: &[(InstrumentKey, DelistingRow)]) -> Result<RecordBatch> {
        let mut columns = instrument_key_columns(rows);
        columns.push(Arc::new(Date32Array::from_iter(
            rows.iter().map(|(_, r)| r.delisting_date),
        )));
        columns.push(Arc::new(Date32Array::from_iter(
            rows.iter().map(|(_, r)| r.announced_on),
        )));
        for value in [
            |r: &DelistingRow| r.announced_precision,
            |r: &DelistingRow| r.source,
            |r: &DelistingRow| r.status,
        ] {
            columns.push(Arc::new(UInt8Array::from_iter_values(
                rows.iter().map(|(_, r)| value(r)),
            )));
        }
        let reason: DictionaryArray<Int32Type> =
            rows.iter().map(|(_, r)| r.reason.as_deref()).collect();
        columns.push(Arc::new(reason));
        batch(Self::schema(), columns)
    }

    fn rows(batch: &RecordBatch) -> Vec<(InstrumentKey, DelistingRow)> {
        let dates = |i: usize, row: usize| {
            let array = batch.column(i).as_primitive::<Date32Type>();
            array.is_valid(row).then(|| array.value(row))
        };
        let byte = |i: usize, row: usize| batch.column(i).as_primitive::<UInt8Type>().value(row);
        instrument_keys(batch)
            .enumerate()
            .map(|(i, key)| {
                let row = DelistingRow {
                    delisting_date: dates(2, i),
                    announced_on: dates(3, i),
                    announced_precision: byte(4, i),
                    source: byte(5, i),
                    status: byte(6, i),
                    reason: dictionary_text(batch.column(7), i),
                };
                (key, row)
            })
            .collect()
    }

    fn key_json(key: InstrumentKey, instruments: &[String]) -> Value {
        instrument_key_json(key, instruments, Self::DATE_COLUMN)
    }

    fn row_json(row: &DelistingRow) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("delisting_date".into(), json!(row.delisting_date.map(Date)));
        map.insert("announced_on".into(), json!(row.announced_on.map(Date)));
        map.insert("announced_precision".into(), json!(row.announced_precision));
        map.insert("source".into(), json!(row.source));
        map.insert("status".into(), json!(row.status));
        map.insert("reason".into(), json!(row.reason));
        map
    }
}

/// Zero-copy column views of a `delisting_notices` chunk.
pub struct DelistingColumns<'a> {
    pub usable_from: &'a [i32],
    delisting_date: &'a arrow_array::Date32Array,
    announced_on: &'a arrow_array::Date32Array,
    offset: usize,
    pub announced_precision: &'a [u8],
    pub source: &'a [u8],
    pub status: &'a [u8],
    pub reason: TextColumn<'a>,
}

impl<'a> DelistingColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        let bytes =
            |i: usize| &chunk.segment.column(i).as_primitive::<UInt8Type>().values()[chunk.rows()];
        DelistingColumns {
            usable_from: chunk.dates(1),
            delisting_date: chunk.segment.column(2).as_primitive::<Date32Type>(),
            announced_on: chunk.segment.column(3).as_primitive::<Date32Type>(),
            offset: chunk.start,
            announced_precision: bytes(4),
            source: bytes(5),
            status: bytes(6),
            reason: TextColumn::new(chunk, 7),
        }
    }

    /// The delisting day of row `i` (`None`: not known).
    pub fn delisting_date(&self, i: usize) -> Option<i32> {
        let i = self.offset + i;
        self.delisting_date
            .is_valid(i)
            .then(|| self.delisting_date.value(i))
    }

    /// The day the delisting was decided, row `i` (`None`: the source does not say).
    pub fn announced_on(&self, i: usize) -> Option<i32> {
        let i = self.offset + i;
        self.announced_on
            .is_valid(i)
            .then(|| self.announced_on.value(i))
    }
}

/// One supervision (監理銘柄) event of an instrument, from the session it is usable in a
/// decision (`usable_from`, the key date) on (docs/spec/data.md §4.11).
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct SupervisionRow {
    /// The day of the designation or of the release.
    pub event_date: i32,
    /// [`EVENT_CONFIRMING`], [`EVENT_REVIEWING`] or [`EVENT_RELEASED`].
    pub event: u8,
    /// [`SUPERVISION_SOURCE_PAGE`] or [`SUPERVISION_SOURCE_ARCHIVE`].
    pub source: u8,
    /// [`STATUS_ACTIVE`] or [`STATUS_CANCELLED`].
    pub status: u8,
}

/// 監理銘柄（確認中）指定.
pub const EVENT_CONFIRMING: u8 = 0;
/// 監理銘柄（審査中）指定.
pub const EVENT_REVIEWING: u8 = 1;
/// 監理銘柄の解除.
pub const EVENT_RELEASED: u8 = 2;
/// The event is from the current page of 指定履歴.
pub const SUPERVISION_SOURCE_PAGE: u8 = 0;
/// The event is from a yearly page of 指定履歴.
pub const SUPERVISION_SOURCE_ARCHIVE: u8 = 1;

pub(crate) struct SupervisionEvents;

impl Relation for SupervisionEvents {
    const NAME: &'static str = "supervision_events";
    const MONTHLY: bool = true;
    const DATE_COLUMN: &'static str = "usable_from";
    type Key = InstrumentKey;
    type Row = SupervisionRow;

    fn schema() -> SchemaRef {
        instrument_schema(
            Self::DATE_COLUMN,
            vec![
                Field::new("event_date", DataType::Date32, false),
                Field::new("event", DataType::UInt8, false),
                Field::new("source", DataType::UInt8, false),
                Field::new("status", DataType::UInt8, false),
            ],
        )
    }

    fn key_date(key: InstrumentKey) -> i32 {
        key.1
    }

    fn keys(batch: &RecordBatch) -> Vec<InstrumentKey> {
        instrument_keys(batch).collect()
    }

    fn to_batch(rows: &[(InstrumentKey, SupervisionRow)]) -> Result<RecordBatch> {
        let mut columns = instrument_key_columns(rows);
        columns.push(Arc::new(Date32Array::from_iter_values(
            rows.iter().map(|(_, r)| r.event_date),
        )));
        for value in [
            |r: &SupervisionRow| r.event,
            |r: &SupervisionRow| r.source,
            |r: &SupervisionRow| r.status,
        ] {
            columns.push(Arc::new(UInt8Array::from_iter_values(
                rows.iter().map(|(_, r)| value(r)),
            )));
        }
        batch(Self::schema(), columns)
    }

    fn rows(batch: &RecordBatch) -> Vec<(InstrumentKey, SupervisionRow)> {
        let event_dates = batch.column(2).as_primitive::<Date32Type>();
        let byte = |i: usize, row: usize| batch.column(i).as_primitive::<UInt8Type>().value(row);
        instrument_keys(batch)
            .enumerate()
            .map(|(i, key)| {
                let row = SupervisionRow {
                    event_date: event_dates.value(i),
                    event: byte(3, i),
                    source: byte(4, i),
                    status: byte(5, i),
                };
                (key, row)
            })
            .collect()
    }

    fn key_json(key: InstrumentKey, instruments: &[String]) -> Value {
        instrument_key_json(key, instruments, Self::DATE_COLUMN)
    }

    fn row_json(row: &SupervisionRow) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("event_date".into(), json!(Date(row.event_date)));
        map.insert("event".into(), json!(row.event));
        map.insert("source".into(), json!(row.source));
        map.insert("status".into(), json!(row.status));
        map
    }
}

/// Zero-copy column views of a `supervision_events` chunk.
pub struct SupervisionColumns<'a> {
    pub usable_from: &'a [i32],
    event_date: &'a arrow_array::Date32Array,
    offset: usize,
    pub event: &'a [u8],
    pub source: &'a [u8],
    pub status: &'a [u8],
}

impl<'a> SupervisionColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        let bytes =
            |i: usize| &chunk.segment.column(i).as_primitive::<UInt8Type>().values()[chunk.rows()];
        SupervisionColumns {
            usable_from: chunk.dates(1),
            event_date: chunk.segment.column(2).as_primitive::<Date32Type>(),
            offset: chunk.start,
            event: bytes(3),
            source: bytes(4),
            status: bytes(5),
        }
    }

    /// The day of the designation or release of row `i`.
    pub fn event_date(&self, i: usize) -> i32 {
        self.event_date.value(self.offset + i)
    }
}

/// What one day's fetch of the JPX pages got: the rows of each page (`None`: the page was not
/// fetched, or was rejected). A day without a row is a day nothing was fetched.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct DelistingFetch {
    pub list_rows: Option<i32>,
    pub history_rows: Option<i32>,
}

pub(crate) struct DelistingFetches;

impl Relation for DelistingFetches {
    const NAME: &'static str = "delisting_fetches";
    const DATE_COLUMN: &'static str = "date";
    type Key = i32;
    type Row = DelistingFetch;

    fn schema() -> SchemaRef {
        Arc::new(Schema::new(vec![
            Field::new(Self::DATE_COLUMN, DataType::Date32, false),
            Field::new("list_rows", DataType::Int32, true),
            Field::new("history_rows", DataType::Int32, true),
        ]))
    }

    fn key_date(key: i32) -> i32 {
        key
    }

    fn keys(batch: &RecordBatch) -> Vec<i32> {
        date_keys(batch).to_vec()
    }

    fn to_batch(rows: &[(i32, DelistingFetch)]) -> Result<RecordBatch> {
        batch(
            Self::schema(),
            vec![
                Arc::new(Date32Array::from_iter_values(rows.iter().map(|(d, _)| *d))),
                Arc::new(Int32Array::from_iter(rows.iter().map(|(_, r)| r.list_rows))),
                Arc::new(Int32Array::from_iter(
                    rows.iter().map(|(_, r)| r.history_rows),
                )),
            ],
        )
    }

    fn rows(batch: &RecordBatch) -> Vec<(i32, DelistingFetch)> {
        let get = |i: usize, row: usize| {
            let array = batch.column(i).as_primitive::<Int32Type>();
            array.is_valid(row).then(|| array.value(row))
        };
        date_keys(batch)
            .iter()
            .enumerate()
            .map(|(i, d)| {
                (
                    *d,
                    DelistingFetch {
                        list_rows: get(1, i),
                        history_rows: get(2, i),
                    },
                )
            })
            .collect()
    }

    fn key_json(key: i32, _: &[String]) -> Value {
        date_key_json(key, Self::DATE_COLUMN)
    }

    fn row_json(row: &DelistingFetch) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("list_rows".into(), json!(row.list_rows));
        map.insert("history_rows".into(), json!(row.history_rows));
        map
    }
}

/// The numbers of a `margin_interest` row, in column order: the shares sold short and bought
/// on margin (J-Quants `ShrtVol`, `LongVol`), of negotiable margin (`ShrtNegVol`,
/// `LongNegVol`) and of standardized margin (`ShrtStdVol`, `LongStdVol`), then the same six
/// in yen (`ShrtVal`, …; told only for the days the source tells them).
pub const MARGIN_NUMBERS: [&str; 12] = [
    "short",
    "long",
    "short_negotiable",
    "long_negotiable",
    "short_standardized",
    "long_standardized",
    "short_value",
    "long_value",
    "short_negotiable_value",
    "long_negotiable_value",
    "short_standardized_value",
    "long_standardized_value",
];

/// The outstanding margin trades of an instrument as of `date`, keyed by the day they were
/// published (`published`: a decision of a later session may read the row; docs/spec/data.md
/// §4.17).
#[derive(Clone, PartialEq, Debug)]
pub struct MarginRow {
    /// The day the balance is of (J-Quants `Date`, 申込日).
    pub date: i32,
    /// Whether the source told the day of publication (`PubDate`); otherwise `published`
    /// is the second session after `date` by the exchange's rule calendar.
    pub told: bool,
    /// J-Quants `IssType`: 1 信用, 2 貸借, 3 その他 (0: not told).
    pub issue_type: u8,
    /// [`MARGIN_NUMBERS`].
    pub numbers: [Option<f64>; 12],
}

pub(crate) struct MarginInterest;

impl Relation for MarginInterest {
    const NAME: &'static str = "margin_interest";
    const MONTHLY: bool = true;
    const DATE_COLUMN: &'static str = "published";
    type Key = InstrumentKey;
    type Row = MarginRow;

    fn schema() -> SchemaRef {
        let mut values = vec![
            Field::new("date", DataType::Date32, false),
            Field::new("told", DataType::UInt8, false),
            Field::new("issue_type", DataType::UInt8, false),
        ];
        values.extend(
            MARGIN_NUMBERS
                .iter()
                .map(|name| Field::new(*name, DataType::Float64, true)),
        );
        instrument_schema(Self::DATE_COLUMN, values)
    }

    fn key_date(key: InstrumentKey) -> i32 {
        key.1
    }

    fn keys(batch: &RecordBatch) -> Vec<InstrumentKey> {
        instrument_keys(batch).collect()
    }

    fn to_batch(rows: &[(InstrumentKey, MarginRow)]) -> Result<RecordBatch> {
        let mut columns = instrument_key_columns(rows);
        columns.push(Arc::new(Date32Array::from_iter_values(
            rows.iter().map(|(_, r)| r.date),
        )));
        columns.push(Arc::new(UInt8Array::from_iter_values(
            rows.iter().map(|(_, r)| u8::from(r.told)),
        )));
        columns.push(Arc::new(UInt8Array::from_iter_values(
            rows.iter().map(|(_, r)| r.issue_type),
        )));
        for k in 0..MARGIN_NUMBERS.len() {
            columns.push(Arc::new(Float64Array::from_iter(
                rows.iter().map(|(_, r)| r.numbers[k]),
            )));
        }
        batch(Self::schema(), columns)
    }

    fn rows(batch: &RecordBatch) -> Vec<(InstrumentKey, MarginRow)> {
        let columns = MarginColumns::new(&Chunk::whole(batch));
        instrument_keys(batch)
            .enumerate()
            .map(|(i, key)| (key, columns.row(i)))
            .collect()
    }

    fn key_json(key: InstrumentKey, instruments: &[String]) -> Value {
        instrument_key_json(key, instruments, Self::DATE_COLUMN)
    }

    fn row_json(row: &MarginRow) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("date".into(), json!(Date(row.date)));
        map.insert("told".into(), json!(row.told));
        map.insert("issue_type".into(), json!(row.issue_type));
        for (name, number) in MARGIN_NUMBERS.iter().zip(row.numbers) {
            map.insert((*name).into(), json!(number));
        }
        map
    }
}

/// Zero-copy column views of a `margin_interest` chunk.
pub struct MarginColumns<'a> {
    pub published: &'a [i32],
    pub date: &'a [i32],
    pub told: &'a [u8],
    pub issue_type: &'a [u8],
    /// [`MARGIN_NUMBERS`].
    pub numbers: [NullableF64<'a>; 12],
}

impl<'a> MarginColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        let bytes =
            |i: usize| &chunk.segment.column(i).as_primitive::<UInt8Type>().values()[chunk.rows()];
        MarginColumns {
            published: chunk.dates(1),
            date: chunk.dates(2),
            told: bytes(3),
            issue_type: bytes(4),
            numbers: std::array::from_fn(|k| chunk.nullable_f64(5 + k)),
        }
    }

    /// Row `i` (from the chunk's first row).
    pub fn row(&self, i: usize) -> MarginRow {
        MarginRow {
            date: self.date[i],
            told: self.told[i] != 0,
            issue_type: self.issue_type[i],
            numbers: std::array::from_fn(|k| self.numbers[k].get(i)),
        }
    }
}

/// The yen sold in a sector of the 33 on a day, in column order: by orders that are not
/// short sales (J-Quants `SellExShortVa`), by short sales under the price restriction
/// (`ShrtWithResVa`) and by short sales outside it (`ShrtNoResVa`).
pub const SHORT_RATIO_VALUES: [&str; 3] = ["sell_ex_short", "short_restricted", "short_other"];

/// `short_ratio`: per day and sector of the 33 (its code as a number: `0050` is 50), the
/// yen sold (docs/spec/data.md §4.17). The day is the day traded; the figures are published
/// after the close, so a decision of a later session may read them.
pub(crate) struct ShortRatio;

impl Relation for ShortRatio {
    const NAME: &'static str = "short_ratio";
    const DATE_COLUMN: &'static str = "date";
    type Key = (i32, u32);
    type Row = [Option<f64>; 3];

    fn schema() -> SchemaRef {
        let mut fields = vec![
            Field::new(Self::DATE_COLUMN, DataType::Date32, false),
            Field::new("sector33", DataType::UInt32, false),
        ];
        fields.extend(
            SHORT_RATIO_VALUES
                .iter()
                .map(|name| Field::new(*name, DataType::Float64, true)),
        );
        Arc::new(Schema::new(fields))
    }

    fn key_date((date, _): (i32, u32)) -> i32 {
        date
    }

    fn keys(batch: &RecordBatch) -> Vec<(i32, u32)> {
        let sectors = batch.column(1).as_primitive::<UInt32Type>().values();
        date_keys(batch)
            .iter()
            .copied()
            .zip(sectors.iter().copied())
            .collect()
    }

    fn to_batch(rows: &[((i32, u32), [Option<f64>; 3])]) -> Result<RecordBatch> {
        let mut columns: Vec<ArrayRef> = vec![
            Arc::new(Date32Array::from_iter_values(
                rows.iter().map(|((date, _), _)| *date),
            )),
            Arc::new(UInt32Array::from_iter_values(
                rows.iter().map(|((_, sector), _)| *sector),
            )),
        ];
        for k in 0..SHORT_RATIO_VALUES.len() {
            columns.push(Arc::new(Float64Array::from_iter(
                rows.iter().map(|(_, values)| values[k]),
            )));
        }
        batch(Self::schema(), columns)
    }

    fn rows(batch: &RecordBatch) -> Vec<((i32, u32), [Option<f64>; 3])> {
        let columns = ShortRatioColumns::new(&Chunk::whole(batch));
        Self::keys(batch)
            .into_iter()
            .enumerate()
            .map(|(i, key)| (key, std::array::from_fn(|k| columns.values[k].get(i))))
            .collect()
    }

    fn key_json((date, sector): (i32, u32), _: &[String]) -> Value {
        json!({ Self::DATE_COLUMN: Date(date), "sector33": sector })
    }

    fn row_json(row: &[Option<f64>; 3]) -> Map<String, Value> {
        SHORT_RATIO_VALUES
            .iter()
            .zip(row)
            .map(|(name, value)| ((*name).to_owned(), json!(value)))
            .collect()
    }
}

/// Zero-copy column views of a `short_ratio` chunk.
pub struct ShortRatioColumns<'a> {
    pub dates: &'a [i32],
    pub sector33: &'a [u32],
    /// [`SHORT_RATIO_VALUES`].
    pub values: [NullableF64<'a>; 3],
}

impl<'a> ShortRatioColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        ShortRatioColumns {
            dates: chunk.dates(0),
            sector33: &chunk
                .segment
                .column(1)
                .as_primitive::<UInt32Type>()
                .values()[chunk.rows()],
            values: std::array::from_fn(|k| chunk.nullable_f64(2 + k)),
        }
    }
}

/// The prices of an `index_bars` row, in column order: open, high, low, close (J-Quants
/// `O`, `H`, `L`, `C`; the source tells no volume of an index).
pub const INDEX_BAR_PRICES: [&str; 4] = ["open", "high", "low", "close"];

/// `index_bars`: per day and index (its J-Quants code read as a hexadecimal number: `0000`,
/// TOPIX, is 0 and `002A` is 42), the day's four prices (docs/spec/data.md §4.19).
pub(crate) struct IndexBars;

impl Relation for IndexBars {
    const NAME: &'static str = "index_bars";
    const DATE_COLUMN: &'static str = "date";
    type Key = (i32, u32);
    type Row = [Option<f64>; 4];

    fn schema() -> SchemaRef {
        let mut fields = vec![
            Field::new(Self::DATE_COLUMN, DataType::Date32, false),
            Field::new("index", DataType::UInt32, false),
        ];
        fields.extend(
            INDEX_BAR_PRICES
                .iter()
                .map(|name| Field::new(*name, DataType::Float64, true)),
        );
        Arc::new(Schema::new(fields))
    }

    fn key_date((date, _): (i32, u32)) -> i32 {
        date
    }

    fn keys(batch: &RecordBatch) -> Vec<(i32, u32)> {
        let indices = batch.column(1).as_primitive::<UInt32Type>().values();
        date_keys(batch)
            .iter()
            .copied()
            .zip(indices.iter().copied())
            .collect()
    }

    fn to_batch(rows: &[((i32, u32), [Option<f64>; 4])]) -> Result<RecordBatch> {
        let mut columns: Vec<ArrayRef> = vec![
            Arc::new(Date32Array::from_iter_values(
                rows.iter().map(|((date, _), _)| *date),
            )),
            Arc::new(UInt32Array::from_iter_values(
                rows.iter().map(|((_, index), _)| *index),
            )),
        ];
        for k in 0..INDEX_BAR_PRICES.len() {
            columns.push(Arc::new(Float64Array::from_iter(
                rows.iter().map(|(_, prices)| prices[k]),
            )));
        }
        batch(Self::schema(), columns)
    }

    fn rows(batch: &RecordBatch) -> Vec<((i32, u32), [Option<f64>; 4])> {
        let columns = IndexBarColumns::new(&Chunk::whole(batch));
        Self::keys(batch)
            .into_iter()
            .enumerate()
            .map(|(i, key)| (key, std::array::from_fn(|k| columns.prices[k].get(i))))
            .collect()
    }

    fn key_json((date, index): (i32, u32), _: &[String]) -> Value {
        json!({ Self::DATE_COLUMN: Date(date), "index": format!("{index:04X}") })
    }

    fn row_json(row: &[Option<f64>; 4]) -> Map<String, Value> {
        INDEX_BAR_PRICES
            .iter()
            .zip(row)
            .map(|(name, value)| ((*name).to_owned(), json!(value)))
            .collect()
    }
}

/// Zero-copy column views of an `index_bars` chunk.
pub struct IndexBarColumns<'a> {
    pub dates: &'a [i32],
    /// The index's code as a number (`0000` is 0, `002A` is 42).
    pub index: &'a [u32],
    /// [`INDEX_BAR_PRICES`].
    pub prices: [NullableF64<'a>; 4],
}

impl<'a> IndexBarColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        IndexBarColumns {
            dates: chunk.dates(0),
            index: &chunk
                .segment
                .column(1)
                .as_primitive::<UInt32Type>()
                .values()[chunk.rows()],
            prices: std::array::from_fn(|k| chunk.nullable_f64(2 + k)),
        }
    }
}

/// The numbers of a `margin_alert` row, in column order: the shares sold short and bought on
/// margin outstanding (J-Quants `ShrtOut`, `LongOut`), each with its change from the day
/// before (`…Chg`) and its share of the listed shares in percent (`…Ratio`), the ratio of
/// the two in percent (`SLRatio`), then the negotiable and standardized parts of each with
/// their changes (`ShrtNegOut`, `ShrtNegOutChg`, `ShrtStdOut`, …).
pub const MARGIN_ALERT_NUMBERS: [&str; 15] = [
    "short",
    "short_change",
    "short_ratio",
    "long",
    "long_change",
    "long_ratio",
    "short_long_ratio",
    "short_negotiable",
    "short_negotiable_change",
    "short_standardized",
    "short_standardized_change",
    "long_negotiable",
    "long_negotiable_change",
    "long_standardized",
    "long_standardized_change",
];

/// The reasons a `margin_alert` row is published for, as the bits of `reasons` from the
/// lowest (the keys of J-Quants `PubReason`).
pub const MARGIN_ALERT_REASONS: [&str; 6] = [
    "Restricted",
    "DailyPublication",
    "Monitoring",
    "RestrictedByJSF",
    "PrecautionByJSF",
    "UnclearOrSecOnAlert",
];

/// Key of `margin_alert`: (instrument dictionary position, the day published, the day the
/// balance is of). A correction is a row of the same balance day published later, and a
/// day's publication may hold a corrected earlier day beside its own.
pub(crate) type MarginAlertKey = (u32, i32, i32);

/// The margin trades outstanding of an instrument the exchange publishes daily, keyed by
/// the day published and the day the balance is of (J-Quants `PubDate`, `AppDate`;
/// docs/spec/data.md §4.19).
#[derive(Clone, PartialEq, Debug)]
pub struct MarginAlertRow {
    /// [`MARGIN_ALERT_REASONS`], one bit each.
    pub reasons: u8,
    /// J-Quants `TSEMrgnRegCls`, as told (`None`: not told).
    pub regulation: Option<String>,
    /// [`MARGIN_ALERT_NUMBERS`].
    pub numbers: [Option<f64>; 15],
}

pub(crate) struct MarginAlert;

impl Relation for MarginAlert {
    const NAME: &'static str = "margin_alert";
    const MONTHLY: bool = true;
    const DATE_COLUMN: &'static str = "published";
    type Key = MarginAlertKey;
    type Row = MarginAlertRow;

    fn schema() -> SchemaRef {
        let mut values = vec![
            Field::new("date", DataType::Date32, false),
            Field::new("reasons", DataType::UInt8, false),
            Field::new("regulation", dictionary_type(), true),
        ];
        values.extend(
            MARGIN_ALERT_NUMBERS
                .iter()
                .map(|name| Field::new(*name, DataType::Float64, true)),
        );
        instrument_schema(Self::DATE_COLUMN, values)
    }

    fn key_date(key: MarginAlertKey) -> i32 {
        key.1
    }

    fn keys(batch: &RecordBatch) -> Vec<MarginAlertKey> {
        let dates = batch.column(2).as_primitive::<Date32Type>().values();
        instrument_keys(batch)
            .zip(dates.iter().copied())
            .map(|((instrument, published), date)| (instrument, published, date))
            .collect()
    }

    fn to_batch(rows: &[(MarginAlertKey, MarginAlertRow)]) -> Result<RecordBatch> {
        let mut columns: Vec<ArrayRef> = vec![
            Arc::new(UInt32Array::from_iter_values(
                rows.iter().map(|((i, _, _), _)| *i),
            )),
            Arc::new(Date32Array::from_iter_values(
                rows.iter().map(|((_, p, _), _)| *p),
            )),
            Arc::new(Date32Array::from_iter_values(
                rows.iter().map(|((_, _, d), _)| *d),
            )),
            Arc::new(UInt8Array::from_iter_values(
                rows.iter().map(|(_, r)| r.reasons),
            )),
        ];
        let regulation: DictionaryArray<Int32Type> =
            rows.iter().map(|(_, r)| r.regulation.as_deref()).collect();
        columns.push(Arc::new(regulation));
        for k in 0..MARGIN_ALERT_NUMBERS.len() {
            columns.push(Arc::new(Float64Array::from_iter(
                rows.iter().map(|(_, r)| r.numbers[k]),
            )));
        }
        batch(Self::schema(), columns)
    }

    fn rows(batch: &RecordBatch) -> Vec<(MarginAlertKey, MarginAlertRow)> {
        let columns = MarginAlertColumns::new(&Chunk::whole(batch));
        Self::keys(batch)
            .into_iter()
            .enumerate()
            .map(|(i, key)| (key, columns.row(i)))
            .collect()
    }

    fn key_json((instrument, published, date): MarginAlertKey, ids: &[String]) -> Value {
        json!({
            "instrument_id": ids[instrument as usize],
            Self::DATE_COLUMN: Date(published),
            "date": Date(date),
        })
    }

    fn row_json(row: &MarginAlertRow) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("reasons".into(), json!(row.reasons));
        map.insert("regulation".into(), json!(row.regulation));
        for (name, number) in MARGIN_ALERT_NUMBERS.iter().zip(row.numbers) {
            map.insert((*name).into(), json!(number));
        }
        map
    }
}

/// Zero-copy column views of a `margin_alert` chunk.
pub struct MarginAlertColumns<'a> {
    pub published: &'a [i32],
    /// The day the balance is of (申込日).
    pub date: &'a [i32],
    pub reasons: &'a [u8],
    pub regulation: TextColumn<'a>,
    /// [`MARGIN_ALERT_NUMBERS`].
    pub numbers: [NullableF64<'a>; 15],
}

impl<'a> MarginAlertColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        MarginAlertColumns {
            published: chunk.dates(1),
            date: chunk.dates(2),
            reasons: &chunk.segment.column(3).as_primitive::<UInt8Type>().values()[chunk.rows()],
            regulation: TextColumn::new(chunk, 4),
            numbers: std::array::from_fn(|k| chunk.nullable_f64(5 + k)),
        }
    }

    /// Row `i` (from the chunk's first row).
    pub fn row(&self, i: usize) -> MarginAlertRow {
        MarginAlertRow {
            reasons: self.reasons[i],
            regulation: self.regulation.get(i).map(str::to_owned),
            numbers: std::array::from_fn(|k| self.numbers[k].get(i)),
        }
    }
}

/// Key of `short_positions`: (instrument dictionary position, the day published, the
/// reporter [`short_reporter`] gives, the day the position is of). The source gives no key
/// of its own and tells some reports twice: a report of the same key read again is the same
/// row.
pub(crate) type ShortPositionKey = (u32, i32, u64, i32);

/// The number that stands for who reports a short position in the key of
/// `short_positions`: FNV-1a (64 bits) of the reporter's name, the name of whom they act
/// for and the fund's name as the source tells them, each ended by a zero byte. It never
/// changes, so that the same report read again is the same row.
pub fn short_reporter(reporter: &str, principal: &str, fund: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in [reporter, principal, fund] {
        for byte in part.bytes().chain([0]) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

/// One report of a short position in an instrument, keyed by the day it was published,
/// who reports and the day the position is of (J-Quants `DiscDate`, `CalcDate`;
/// docs/spec/data.md §4.19).
#[derive(Clone, PartialEq, Debug)]
pub struct ShortPositionRow {
    /// The position over the shares outstanding (`ShrtPosToSO`), as told.
    pub ratio: Option<f64>,
    /// The shares (`ShrtPosShares`) and trading units (`ShrtPosUnits`) of the position.
    pub shares: Option<f64>,
    pub units: Option<f64>,
    /// The day of the report before (`PrevRptDate`) and its ratio (`PrevRptRatio`).
    pub previous: Option<i32>,
    pub previous_ratio: Option<f64>,
    /// The reporter's name (`SSName`), the name of whom they act for (`DICName`) and the
    /// fund's (`FundName`), as told.
    pub reporter: Option<String>,
    pub principal: Option<String>,
    pub fund: Option<String>,
    /// The source's remark (`Notes`: a report told twice, one taken back), as told.
    pub notes: Option<String>,
}

pub(crate) struct ShortPositions;

impl Relation for ShortPositions {
    const NAME: &'static str = "short_positions";
    const MONTHLY: bool = true;
    const DATE_COLUMN: &'static str = "published";
    type Key = ShortPositionKey;
    type Row = ShortPositionRow;

    fn schema() -> SchemaRef {
        instrument_schema(
            Self::DATE_COLUMN,
            vec![
                Field::new("reporter_key", DataType::UInt64, false),
                Field::new("calculated", DataType::Date32, false),
                Field::new("ratio", DataType::Float64, true),
                Field::new("shares", DataType::Float64, true),
                Field::new("units", DataType::Float64, true),
                Field::new("previous", DataType::Date32, true),
                Field::new("previous_ratio", DataType::Float64, true),
                Field::new("reporter", dictionary_type(), true),
                Field::new("principal", dictionary_type(), true),
                Field::new("fund", dictionary_type(), true),
                Field::new("notes", dictionary_type(), true),
            ],
        )
    }

    fn key_date(key: ShortPositionKey) -> i32 {
        key.1
    }

    fn keys(batch: &RecordBatch) -> Vec<ShortPositionKey> {
        let reporters = batch.column(2).as_primitive::<UInt64Type>().values();
        let calculated = batch.column(3).as_primitive::<Date32Type>().values();
        instrument_keys(batch)
            .zip(reporters.iter().copied().zip(calculated.iter().copied()))
            .map(|((instrument, published), (reporter, day))| {
                (instrument, published, reporter, day)
            })
            .collect()
    }

    fn to_batch(rows: &[(ShortPositionKey, ShortPositionRow)]) -> Result<RecordBatch> {
        let numbers = |value: fn(&ShortPositionRow) -> Option<f64>| -> ArrayRef {
            Arc::new(Float64Array::from_iter(rows.iter().map(|(_, r)| value(r))))
        };
        let text = |value: fn(&ShortPositionRow) -> Option<&str>| -> ArrayRef {
            let column: DictionaryArray<Int32Type> = rows.iter().map(|(_, r)| value(r)).collect();
            Arc::new(column)
        };
        let columns: Vec<ArrayRef> = vec![
            Arc::new(UInt32Array::from_iter_values(
                rows.iter().map(|((i, _, _, _), _)| *i),
            )),
            Arc::new(Date32Array::from_iter_values(
                rows.iter().map(|((_, d, _, _), _)| *d),
            )),
            Arc::new(UInt64Array::from_iter_values(
                rows.iter().map(|((_, _, r, _), _)| *r),
            )),
            Arc::new(Date32Array::from_iter_values(
                rows.iter().map(|((_, _, _, c), _)| *c),
            )),
            numbers(|r| r.ratio),
            numbers(|r| r.shares),
            numbers(|r| r.units),
            Arc::new(Date32Array::from_iter(rows.iter().map(|(_, r)| r.previous))),
            numbers(|r| r.previous_ratio),
            text(|r| r.reporter.as_deref()),
            text(|r| r.principal.as_deref()),
            text(|r| r.fund.as_deref()),
            text(|r| r.notes.as_deref()),
        ];
        batch(Self::schema(), columns)
    }

    fn rows(batch: &RecordBatch) -> Vec<(ShortPositionKey, ShortPositionRow)> {
        let columns = ShortPositionColumns::new(&Chunk::whole(batch));
        Self::keys(batch)
            .into_iter()
            .enumerate()
            .map(|(i, key)| (key, columns.row(i)))
            .collect()
    }

    fn key_json(key: ShortPositionKey, ids: &[String]) -> Value {
        let (instrument, published, reporter, calculated) = key;
        json!({
            "instrument_id": ids[instrument as usize],
            Self::DATE_COLUMN: Date(published),
            "reporter_key": format!("{reporter:016x}"),
            "calculated": Date(calculated),
        })
    }

    fn row_json(row: &ShortPositionRow) -> Map<String, Value> {
        let mut map = Map::new();
        map.insert("ratio".into(), json!(row.ratio));
        map.insert("shares".into(), json!(row.shares));
        map.insert("units".into(), json!(row.units));
        map.insert("previous".into(), json!(row.previous.map(Date)));
        map.insert("previous_ratio".into(), json!(row.previous_ratio));
        map.insert("reporter".into(), json!(row.reporter));
        map.insert("principal".into(), json!(row.principal));
        map.insert("fund".into(), json!(row.fund));
        map.insert("notes".into(), json!(row.notes));
        map
    }
}

/// The ratio of a short position to the shares outstanding from which a report is public
/// (0.5%, as the fraction the source tells: 金融商品取引法第二条に規定する定義に関する内閣府令
/// 第15条の4). A reporter whose report published last tells less holds no public position.
pub const SHORT_POSITION_PUBLIC_FROM: f64 = 0.005;

/// Zero-copy column views of a `short_positions` chunk.
pub struct ShortPositionColumns<'a> {
    pub published: &'a [i32],
    /// [`short_reporter`].
    pub reporter_key: &'a [u64],
    /// The day the position is of.
    pub calculated: &'a [i32],
    pub ratio: NullableF64<'a>,
    pub shares: NullableF64<'a>,
    pub units: NullableF64<'a>,
    previous: &'a Date32Array,
    pub previous_ratio: NullableF64<'a>,
    pub reporter: TextColumn<'a>,
    pub principal: TextColumn<'a>,
    pub fund: TextColumn<'a>,
    pub notes: TextColumn<'a>,
    offset: usize,
}

impl<'a> ShortPositionColumns<'a> {
    pub fn new(chunk: &Chunk<'a>) -> Self {
        ShortPositionColumns {
            published: chunk.dates(1),
            reporter_key: &chunk
                .segment
                .column(2)
                .as_primitive::<UInt64Type>()
                .values()[chunk.rows()],
            calculated: chunk.dates(3),
            ratio: chunk.nullable_f64(4),
            shares: chunk.nullable_f64(5),
            units: chunk.nullable_f64(6),
            previous: chunk.segment.column(7).as_primitive::<Date32Type>(),
            previous_ratio: chunk.nullable_f64(8),
            reporter: TextColumn::new(chunk, 9),
            principal: TextColumn::new(chunk, 10),
            fund: TextColumn::new(chunk, 11),
            notes: TextColumn::new(chunk, 12),
            offset: chunk.start,
        }
    }

    /// The day of the report before row `i`'s (`None`: not told).
    pub fn previous(&self, i: usize) -> Option<i32> {
        let i = self.offset + i;
        self.previous.is_valid(i).then(|| self.previous.value(i))
    }

    /// Row `i` (from the chunk's first row).
    pub fn row(&self, i: usize) -> ShortPositionRow {
        ShortPositionRow {
            ratio: self.ratio.get(i),
            shares: self.shares.get(i),
            units: self.units.get(i),
            previous: self.previous(i),
            previous_ratio: self.previous_ratio.get(i),
            reporter: self.reporter.get(i).map(str::to_owned),
            principal: self.principal.get(i).map(str::to_owned),
            fund: self.fund.get(i).map(str::to_owned),
            notes: self.notes.get(i).map(str::to_owned),
        }
    }
}

/// The instrument dictionary: position `i` is the instrument id stored as `instrument = i`.
/// It only grows, so stored positions stay valid across views.
pub(crate) fn instruments_schema() -> SchemaRef {
    Arc::new(Schema::new(vec![Field::new(
        "instrument_id",
        DataType::Utf8,
        false,
    )]))
}

pub(crate) fn instruments_batch(ids: &[String]) -> Result<RecordBatch> {
    batch(
        instruments_schema(),
        vec![Arc::new(StringArray::from_iter_values(ids))],
    )
}
