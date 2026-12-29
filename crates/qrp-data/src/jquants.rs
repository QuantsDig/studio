//! Validation of already-received J-Quants V2 response bodies into normalized records.

use std::collections::HashSet;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::date::Date;
use crate::error::Rejection;
use crate::ingest::DailyRecord;
use crate::relation::Bar;

/// Whether `id` is what [`instrument_id`] gives for some `Code`: `JP_` and four characters of
/// digits and capitals, or five of them with a last digit other than `0`.
pub(crate) fn is_instrument_id(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("JP_") else {
        return false;
    };
    let bytes = rest.as_bytes();
    let head = |b: &u8| b.is_ascii_digit() || b.is_ascii_uppercase();
    match bytes.len() {
        4 => bytes.iter().all(head),
        5 => bytes[..4].iter().all(head) && bytes[4].is_ascii_digit() && bytes[4] != b'0',
        _ => false,
    }
}

/// Maps a J-Quants `Code` to the instrument id: `JP_` + the first four characters when the
/// fifth digit is `0`, otherwise `JP_` + the whole code.
pub fn instrument_id(code: &str) -> Result<String, Rejection> {
    let bytes = code.as_bytes();
    let valid = bytes.len() == 5
        && bytes[..4]
            .iter()
            .all(|b| b.is_ascii_digit() || b.is_ascii_uppercase())
        && bytes[4].is_ascii_digit();
    if !valid {
        return Err(Rejection::JquantsInvalidInstrumentCode);
    }
    Ok(if bytes[4] == b'0' {
        format!("JP_{}", &code[..4])
    } else {
        format!("JP_{code}")
    })
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MasterRecord {
    pub instrument_id: String,
    pub effective_from: Date,
    pub code: String,
    pub name: Option<String>,
    pub sector33_code: Option<String>,
    pub sector33_name: Option<String>,
    pub market_code: Option<String>,
    pub product_category: Option<String>,
    pub scale_category: Option<String>,
    pub margin_code: Option<String>,
}

/// One row of `equities/valuation`: the market capitalization in millions of yen.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ValuationRecord {
    pub instrument_id: String,
    pub date: Date,
    pub market_cap: Option<f64>,
}

/// The response envelope. A remaining `pagination_key` means the body is one page of an
/// unfinished response, which is rejected so that a partial response is never published.
#[derive(Deserialize)]
struct Envelope<T> {
    data: Vec<T>,
    #[serde(default)]
    pagination_key: Value,
}

fn rows<T: DeserializeOwned>(body: &[u8]) -> Result<Vec<T>, Rejection> {
    let envelope: Envelope<T> =
        serde_json::from_slice(body).map_err(|_| Rejection::JquantsInvalidResponse)?;
    if !envelope.pagination_key.is_null() {
        return Err(Rejection::JquantsInvalidResponse);
    }
    Ok(envelope.data)
}

/// The J-Quants endpoints whose rows this module reads.
pub const JQUANTS_ENDPOINTS: [&str; 13] = [
    "equities/bars/daily",
    "equities/master",
    "equities/valuation",
    "indices/bars/daily/topix",
    "markets/calendar",
    "fins/summary",
    "fins/earnings-date",
    "markets/margin-interest",
    "markets/short-ratio",
    "markets/short-sale-report",
    "markets/margin-alert",
    "indices/bars/daily",
    "equities/investor-types",
];

/// The names of the fields this module reads of a row of `endpoint` (one of
/// [`JQUANTS_ENDPOINTS`]), taken from the type the rows are read into, so that the list
/// cannot differ from what is read.
pub fn jquants_read_fields(endpoint: &str) -> Option<&'static [&'static str]> {
    Some(match endpoint {
        "equities/bars/daily" => read_fields::<DailyRow>(),
        "equities/master" => read_fields::<MasterRow>(),
        "equities/valuation" => read_fields::<ValuationRow>(),
        "indices/bars/daily/topix" => read_fields::<TopixRow>(),
        "markets/calendar" => read_fields::<CalendarRow>(),
        "fins/summary" => read_fields::<SummaryRow>(),
        "fins/earnings-date" => read_fields::<EarningsDateRow>(),
        "markets/margin-interest" => read_fields::<MarginInterestRow>(),
        "markets/short-ratio" => read_fields::<ShortRatioRow>(),
        "markets/short-sale-report" => read_fields::<ShortSaleReportRow>(),
        "markets/margin-alert" => read_fields::<MarginAlertSourceRow>(),
        "indices/bars/daily" => read_fields::<IndexBarRow>(),
        "equities/investor-types" => read_fields::<InvestorTypesRow>(),
        _ => return None,
    })
}

/// The field names `T` asks a deserializer for: what `serde`'s derive passes to
/// `deserialize_struct` (the renamed names). Empty for a type that is not such a struct.
fn read_fields<T: DeserializeOwned>() -> &'static [&'static str] {
    use serde::de::{Deserializer, Error, Visitor, value};

    struct Probe<'a>(&'a mut &'static [&'static str]);

    impl<'de> Deserializer<'de> for Probe<'_> {
        type Error = value::Error;

        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
            Err(Self::Error::custom("probe"))
        }

        fn deserialize_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            _: V,
        ) -> Result<V::Value, Self::Error> {
            *self.0 = fields;
            Err(Self::Error::custom("probe"))
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes
            byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct map enum
            identifier ignored_any
        }
    }

    let mut fields: &'static [&'static str] = &[];
    let _ = T::deserialize(Probe(&mut fields));
    fields
}

#[derive(Deserialize)]
struct DailyRow {
    #[serde(rename = "Code", default)]
    code: Value,
    #[serde(rename = "Date", default)]
    date: Value,
    #[serde(rename = "O", default)]
    open: Value,
    #[serde(rename = "H", default)]
    high: Value,
    #[serde(rename = "L", default)]
    low: Value,
    #[serde(rename = "C", default)]
    close: Value,
    #[serde(rename = "Vo", default)]
    volume: Value,
    #[serde(rename = "Va", default)]
    turnover: Value,
    #[serde(rename = "AdjFactor", default)]
    adjustment_factor: Value,
}

fn code_field(value: &Value) -> Result<(String, String), Rejection> {
    let code = value
        .as_str()
        .ok_or(Rejection::JquantsInvalidInstrumentCode)?;
    Ok((instrument_id(code)?, code.to_owned()))
}

fn date_field(value: &Value, rejection: Rejection) -> Result<Date, Rejection> {
    value.as_str().and_then(Date::parse).ok_or(rejection)
}

/// A finite number, null, or the given rejection (booleans and strings included).
fn number_or_null(value: &Value, rejection: Rejection) -> Result<Option<f64>, Rejection> {
    match value {
        Value::Null => Ok(None),
        Value::Number(number) => match number.as_f64() {
            Some(x) if x.is_finite() => Ok(Some(x)),
            _ => Err(rejection),
        },
        _ => Err(rejection),
    }
}

/// Validates one `equities/bars/daily` response body.
pub(crate) fn daily_bars(body: &[u8]) -> Result<Vec<DailyRecord>, Rejection> {
    let rows: Vec<DailyRow> = rows(body)?;
    let mut records = Vec::with_capacity(rows.len());
    let mut keys = HashSet::with_capacity(rows.len());
    let mut priced = 0usize;
    for row in &rows {
        let (instrument_id, _) = code_field(&row.code)?;
        let date = date_field(&row.date, Rejection::JquantsInvalidResponse)?;
        let mut prices = [None; 4];
        for (slot, value) in prices
            .iter_mut()
            .zip([&row.open, &row.high, &row.low, &row.close])
        {
            *slot = number_or_null(value, Rejection::JquantsInvalidPrice)?;
        }
        let volume = number_or_null(&row.volume, Rejection::JquantsInvalidVolume)?;
        if volume.is_some_and(|v| v < 0.0) {
            return Err(Rejection::JquantsInvalidVolume);
        }
        let turnover = number_or_null(&row.turnover, Rejection::JquantsInvalidTurnover)?;
        if turnover.is_some_and(|v| v < 0.0) {
            return Err(Rejection::JquantsInvalidTurnover);
        }
        let adjustment_factor = number_or_null(
            &row.adjustment_factor,
            Rejection::JquantsInvalidAdjustmentFactor,
        )?;
        if adjustment_factor.is_some_and(|f| f <= 0.0) {
            return Err(Rejection::JquantsInvalidAdjustmentFactor);
        }
        let ohlc = match prices {
            [Some(open), Some(high), Some(low), Some(close)] => {
                priced += 1;
                Some(Bar {
                    open,
                    high,
                    low,
                    close,
                    volume,
                    turnover,
                })
            }
            _ => None,
        };
        if !keys.insert((instrument_id.clone(), date)) {
            return Err(Rejection::JquantsInvalidResponse);
        }
        records.push(DailyRecord {
            instrument_id,
            date,
            ohlc,
            adjustment_factor,
        });
    }
    if priced == 0 {
        return Err(Rejection::JquantsDailyNotAvailable);
    }
    Ok(records)
}

#[derive(Deserialize)]
struct MasterRow {
    #[serde(rename = "Code", default)]
    code: Value,
    #[serde(rename = "Date", default)]
    date: Value,
    #[serde(rename = "CoName", default)]
    name: Value,
    #[serde(rename = "S33", default)]
    sector33_code: Value,
    #[serde(rename = "S33Nm", default)]
    sector33_name: Value,
    #[serde(rename = "Mkt", default)]
    market_code: Value,
    #[serde(rename = "ProdCat", default)]
    product_category: Value,
    #[serde(rename = "ScaleCat", default)]
    scale_category: Value,
    #[serde(rename = "Mrgn", default)]
    margin_code: Value,
}

fn text_or_null(value: &Value) -> Result<Option<String>, Rejection> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text.clone())),
        _ => Err(Rejection::JquantsInvalidResponse),
    }
}

/// Validates one `equities/master` response body.
pub(crate) fn master(body: &[u8]) -> Result<Vec<MasterRecord>, Rejection> {
    let rows: Vec<MasterRow> = rows(body)?;
    let mut keys = HashSet::with_capacity(rows.len());
    let mut records = Vec::with_capacity(rows.len());
    for row in &rows {
        let (instrument_id, code) = code_field(&row.code)?;
        let effective_from = date_field(&row.date, Rejection::JquantsInvalidResponse)?;
        if !keys.insert((instrument_id.clone(), effective_from)) {
            return Err(Rejection::JquantsInvalidResponse);
        }
        records.push(MasterRecord {
            instrument_id,
            effective_from,
            code,
            name: text_or_null(&row.name)?,
            sector33_code: text_or_null(&row.sector33_code)?,
            sector33_name: text_or_null(&row.sector33_name)?,
            market_code: text_or_null(&row.market_code)?,
            product_category: text_or_null(&row.product_category)?,
            scale_category: text_or_null(&row.scale_category)?,
            margin_code: text_or_null(&row.margin_code)?,
        });
    }
    Ok(records)
}

/// A finite number, a string holding one, or null (also `""`). The shapes of the valuation
/// and TOPIX responses are not confirmed against a live response, so a numeric string is
/// accepted as well.
fn lenient_number(value: &Value, rejection: Rejection) -> Result<Option<f64>, Rejection> {
    match value {
        Value::String(text) if text.is_empty() => Ok(None),
        Value::String(text) => match text.parse::<f64>() {
            Ok(x) if x.is_finite() => Ok(Some(x)),
            _ => Err(rejection),
        },
        other => number_or_null(other, rejection),
    }
}

#[derive(Deserialize)]
struct ValuationRow {
    #[serde(rename = "Code", default)]
    code: Value,
    #[serde(rename = "Date", default)]
    date: Value,
    #[serde(rename = "MktCap", default)]
    market_cap: Value,
}

/// Validates one `equities/valuation` response body. Only `MktCap` is kept; it must be a
/// non-negative finite number or null.
pub(crate) fn valuation(body: &[u8]) -> Result<Vec<ValuationRecord>, Rejection> {
    let rows: Vec<ValuationRow> = rows(body)?;
    let mut keys = HashSet::with_capacity(rows.len());
    let mut records = Vec::with_capacity(rows.len());
    for row in &rows {
        let (instrument_id, _) = code_field(&row.code)?;
        let date = date_field(&row.date, Rejection::JquantsInvalidResponse)?;
        let market_cap = lenient_number(&row.market_cap, Rejection::JquantsInvalidMarketCap)?;
        if market_cap.is_some_and(|v| v < 0.0) {
            return Err(Rejection::JquantsInvalidMarketCap);
        }
        if !keys.insert((instrument_id.clone(), date)) {
            return Err(Rejection::JquantsInvalidResponse);
        }
        records.push(ValuationRecord {
            instrument_id,
            date,
            market_cap,
        });
    }
    Ok(records)
}

#[derive(Deserialize)]
struct TopixRow {
    #[serde(rename = "Date", default)]
    date: Value,
    #[serde(rename = "O", default)]
    open: Value,
    #[serde(rename = "H", default)]
    high: Value,
    #[serde(rename = "L", default)]
    low: Value,
    #[serde(rename = "C", default)]
    close: Value,
}

/// One TOPIX day: open, high, low and close.
pub(crate) type TopixDay = (Date, [Option<f64>; 4]);

/// Validates one `indices/bars/daily/topix` response body: per day the open, high, low and
/// close, each a positive finite number or null.
pub(crate) fn topix(body: &[u8]) -> Result<Vec<TopixDay>, Rejection> {
    let rows: Vec<TopixRow> = rows(body)?;
    let mut days = Vec::with_capacity(rows.len());
    let mut keys = HashSet::with_capacity(rows.len());
    for row in &rows {
        let date = date_field(&row.date, Rejection::JquantsInvalidResponse)?;
        let mut prices = [None; 4];
        for (slot, value) in prices
            .iter_mut()
            .zip([&row.open, &row.high, &row.low, &row.close])
        {
            *slot = lenient_number(value, Rejection::JquantsInvalidPrice)?;
            if slot.is_some_and(|x| x <= 0.0) {
                return Err(Rejection::JquantsInvalidPrice);
            }
        }
        if !keys.insert(date) {
            return Err(Rejection::JquantsInvalidResponse);
        }
        days.push((date, prices));
    }
    Ok(days)
}

#[derive(Deserialize)]
struct MarginInterestRow {
    #[serde(rename = "Code", default)]
    code: Value,
    #[serde(rename = "Date", default)]
    date: Value,
    #[serde(rename = "PubDate", default)]
    published: Value,
    #[serde(rename = "IssType", default)]
    issue_type: Value,
    #[serde(rename = "ShrtVol", default)]
    shrt_vol: Value,
    #[serde(rename = "LongVol", default)]
    long_vol: Value,
    #[serde(rename = "ShrtNegVol", default)]
    shrt_neg_vol: Value,
    #[serde(rename = "LongNegVol", default)]
    long_neg_vol: Value,
    #[serde(rename = "ShrtStdVol", default)]
    shrt_std_vol: Value,
    #[serde(rename = "LongStdVol", default)]
    long_std_vol: Value,
    #[serde(rename = "ShrtVal", default)]
    shrt_val: Value,
    #[serde(rename = "LongVal", default)]
    long_val: Value,
    #[serde(rename = "ShrtNegVal", default)]
    shrt_neg_val: Value,
    #[serde(rename = "LongNegVal", default)]
    long_neg_val: Value,
    #[serde(rename = "ShrtStdVal", default)]
    shrt_std_val: Value,
    #[serde(rename = "LongStdVal", default)]
    long_std_val: Value,
}

impl MarginInterestRow {
    /// The numbers of [`crate::MARGIN_NUMBERS`], in that order.
    fn numbers(&self) -> [&Value; 12] {
        [
            &self.shrt_vol,
            &self.long_vol,
            &self.shrt_neg_vol,
            &self.long_neg_vol,
            &self.shrt_std_vol,
            &self.long_std_vol,
            &self.shrt_val,
            &self.long_val,
            &self.shrt_neg_val,
            &self.long_neg_val,
            &self.shrt_std_val,
            &self.long_std_val,
        ]
    }
}

/// One row of `markets/margin-interest`.
pub(crate) struct MarginRecord {
    pub instrument_id: String,
    /// The day the balance is of (申込日).
    pub date: Date,
    /// The day it was published, where the source tells it.
    pub published: Option<Date>,
    pub issue_type: u8,
    pub numbers: [Option<f64>; 12],
}

/// Validates one `markets/margin-interest` response body: per instrument and day (once),
/// the numbers of [`crate::MARGIN_NUMBERS`], each a non-negative finite number, a string
/// holding one, or absent (null, `""`, not in the row). A day of publication, where told,
/// is not before the day of the balance.
pub(crate) fn margin_interest(body: &[u8]) -> Result<Vec<MarginRecord>, Rejection> {
    let rows: Vec<MarginInterestRow> = rows(body)?;
    let mut keys = HashSet::with_capacity(rows.len());
    let mut records = Vec::with_capacity(rows.len());
    for row in &rows {
        let (instrument_id, _) = code_field(&row.code)?;
        let date = date_field(&row.date, Rejection::JquantsInvalidResponse)?;
        let published = match &row.published {
            Value::Null => None,
            Value::String(text) if text.is_empty() => None,
            told => Some(date_field(told, Rejection::JquantsInvalidResponse)?),
        };
        if published.is_some_and(|published| published < date) {
            return Err(Rejection::JquantsInvalidResponse);
        }
        let issue_type = match &row.issue_type {
            Value::Null => 0,
            Value::String(text) if text.is_empty() => 0,
            Value::String(text) => text
                .parse::<u8>()
                .map_err(|_| Rejection::JquantsInvalidResponse)?,
            Value::Number(number) => number
                .as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .ok_or(Rejection::JquantsInvalidResponse)?,
            _ => return Err(Rejection::JquantsInvalidResponse),
        };
        let mut numbers = [None; 12];
        for (slot, value) in numbers.iter_mut().zip(row.numbers()) {
            *slot = lenient_number(value, Rejection::JquantsInvalidResponse)?;
            if slot.is_some_and(|x| x < 0.0) {
                return Err(Rejection::JquantsInvalidResponse);
            }
        }
        if !keys.insert((instrument_id.clone(), date)) {
            return Err(Rejection::JquantsInvalidResponse);
        }
        records.push(MarginRecord {
            instrument_id,
            date,
            published,
            issue_type,
            numbers,
        });
    }
    Ok(records)
}

#[derive(Deserialize)]
struct ShortRatioRow {
    #[serde(rename = "Date", default)]
    date: Value,
    #[serde(rename = "S33", default)]
    sector: Value,
    #[serde(rename = "SellExShortVa", default)]
    sell_ex_short: Value,
    #[serde(rename = "ShrtWithResVa", default)]
    short_restricted: Value,
    #[serde(rename = "ShrtNoResVa", default)]
    short_other: Value,
}

/// One row of `markets/short-ratio`: the day, the sector's code as a number, and the yen of
/// [`crate::SHORT_RATIO_VALUES`].
pub(crate) type ShortRatioRecord = (Date, u32, [Option<f64>; 3]);

/// Validates one `markets/short-ratio` response body: per day and sector (once; the code
/// is digits), three non-negative finite amounts or nulls.
pub(crate) fn short_ratio(body: &[u8]) -> Result<Vec<ShortRatioRecord>, Rejection> {
    let rows: Vec<ShortRatioRow> = rows(body)?;
    let mut keys = HashSet::with_capacity(rows.len());
    let mut records = Vec::with_capacity(rows.len());
    for row in &rows {
        let date = date_field(&row.date, Rejection::JquantsInvalidResponse)?;
        let sector = row
            .sector
            .as_str()
            .filter(|code| !code.is_empty() && code.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|code| code.parse::<u32>().ok())
            .ok_or(Rejection::JquantsInvalidResponse)?;
        let mut values = [None; 3];
        for (slot, value) in
            values
                .iter_mut()
                .zip([&row.sell_ex_short, &row.short_restricted, &row.short_other])
        {
            *slot = lenient_number(value, Rejection::JquantsInvalidResponse)?;
            if slot.is_some_and(|x| x < 0.0) {
                return Err(Rejection::JquantsInvalidResponse);
            }
        }
        if !keys.insert((date, sector)) {
            return Err(Rejection::JquantsInvalidResponse);
        }
        records.push((date, sector, values));
    }
    Ok(records)
}

#[derive(Deserialize)]
struct ShortSaleReportRow {
    #[serde(rename = "DiscDate", default)]
    published: Value,
    #[serde(rename = "CalcDate", default)]
    calculated: Value,
    #[serde(rename = "Code", default)]
    code: Value,
    #[serde(rename = "SSName", default)]
    reporter: Value,
    #[serde(rename = "DICName", default)]
    principal: Value,
    #[serde(rename = "FundName", default)]
    fund: Value,
    #[serde(rename = "ShrtPosToSO", default)]
    ratio: Value,
    #[serde(rename = "ShrtPosShares", default)]
    shares: Value,
    #[serde(rename = "ShrtPosUnits", default)]
    units: Value,
    #[serde(rename = "PrevRptDate", default)]
    previous: Value,
    #[serde(rename = "PrevRptRatio", default)]
    previous_ratio: Value,
    #[serde(rename = "Notes", default)]
    notes: Value,
}

/// One row of `markets/short-sale-report`.
pub(crate) struct ShortSaleRecord {
    pub instrument_id: String,
    pub published: Date,
    pub calculated: Date,
    /// [`crate::short_reporter`] of the names told.
    pub reporter_key: u64,
    pub row: crate::ShortPositionRow,
}

/// A text told (`""` and null: none), or the rejection for another type.
fn text_or_none(value: &Value) -> Result<Option<String>, Rejection> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) if text.is_empty() => Ok(None),
        Value::String(text) => Ok(Some(text.clone())),
        _ => Err(Rejection::JquantsInvalidResponse),
    }
}

/// A day told (`""` and null: none), or the rejection.
fn date_or_none(value: &Value) -> Result<Option<Date>, Rejection> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) if text.is_empty() => Ok(None),
        told => date_field(told, Rejection::JquantsInvalidResponse).map(Some),
    }
}

/// Validates one `markets/short-sale-report` response body: per report its instrument, the
/// day published and the day the position is of (not after the day published), the names
/// as texts, and the ratios, shares and units as non-negative finite numbers (a number, a
/// string holding one, or absent). The previous report's day and ratio are none when the
/// source writes `"-"` for them (its mark for "nothing before", as in `markets/margin-alert`).
/// The source gives no key and tells some reports twice, so the same report twice in a body
/// is not rejected.
pub(crate) fn short_sale_report(body: &[u8]) -> Result<Vec<ShortSaleRecord>, Rejection> {
    short_sale_report_checked(body).map_err(|(rejection, _)| rejection)
}

/// Which field of a `markets/short-sale-report` body is not as [`short_sale_report`] reads
/// it, and how, without any value of the body: what a person tells when a day is rejected.
/// `None` for a body that is read.
pub fn short_sale_report_refusal(body: &[u8]) -> Option<String> {
    short_sale_report_checked(body).err().map(|(_, what)| what)
}

/// How a JSON value that was not read is spelled, without the value.
fn kind_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(number) if number.as_f64().is_some_and(|x| x < 0.0) => "a negative number",
        Value::Number(_) => "a number",
        Value::String(text) if text.is_empty() => "an empty string",
        Value::String(text) if text.len() == 8 && text.bytes().all(|b| b.is_ascii_digit()) => {
            "a string of 8 digits"
        }
        Value::String(text) if text.parse::<f64>().is_ok_and(|x| x < 0.0) => {
            "a string holding a negative number"
        }
        Value::String(text) if text.parse::<f64>().is_ok() => "a string holding a number",
        Value::String(text) if text.len() == 10 => "a string of 10 characters",
        Value::String(text) if text.len() == 1 => "a string of 1 character",
        Value::String(_) => "another string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

/// What is told of a field that was not read: its name and how its value is spelled.
fn refusal(field: &str, value: &Value) -> String {
    format!("{field} is {}", kind_of(value))
}

fn short_sale_report_checked(body: &[u8]) -> Result<Vec<ShortSaleRecord>, (Rejection, String)> {
    let invalid = Rejection::JquantsInvalidResponse;
    let rows: Vec<ShortSaleReportRow> =
        rows(body).map_err(|rejection| (rejection, "the body is not {data: [...]}".to_owned()))?;
    let mut records = Vec::with_capacity(rows.len());
    for row in &rows {
        let (instrument_id, _) =
            code_field(&row.code).map_err(|rejection| (rejection, refusal("Code", &row.code)))?;
        let day = |field: &'static str, value: &Value| {
            date_field(value, invalid).map_err(|rejection| (rejection, refusal(field, value)))
        };
        let published = day("DiscDate", &row.published)?;
        let calculated = day("CalcDate", &row.calculated)?;
        if calculated > published {
            return Err((invalid, "CalcDate is after DiscDate".to_owned()));
        }
        let number = |field: &'static str, value: &Value| match lenient_number(value, invalid) {
            Ok(Some(x)) if x < 0.0 => Err((invalid, refusal(field, value))),
            Ok(number) => Ok(number),
            Err(rejection) => Err((rejection, refusal(field, value))),
        };
        let text = |field: &'static str, value: &Value| {
            text_or_none(value).map_err(|rejection| (rejection, refusal(field, value)))
        };
        // The source's mark for "no report before".
        let none_before = |value: &Value| value.as_str() == Some("-");
        let reporter = text("SSName", &row.reporter)?;
        let principal = text("DICName", &row.principal)?;
        let fund = text("FundName", &row.fund)?;
        let reporter_key = crate::short_reporter(
            reporter.as_deref().unwrap_or(""),
            principal.as_deref().unwrap_or(""),
            fund.as_deref().unwrap_or(""),
        );
        let previous = if none_before(&row.previous) {
            None
        } else {
            date_or_none(&row.previous)
                .map_err(|rejection| (rejection, refusal("PrevRptDate", &row.previous)))?
        };
        let previous_ratio = if none_before(&row.previous_ratio) {
            None
        } else {
            number("PrevRptRatio", &row.previous_ratio)?
        };
        records.push(ShortSaleRecord {
            instrument_id,
            published,
            calculated,
            reporter_key,
            row: crate::ShortPositionRow {
                ratio: number("ShrtPosToSO", &row.ratio)?,
                shares: number("ShrtPosShares", &row.shares)?,
                units: number("ShrtPosUnits", &row.units)?,
                previous: previous.map(|day| day.0),
                previous_ratio,
                reporter,
                principal,
                fund,
                notes: text("Notes", &row.notes)?,
            },
        });
    }
    Ok(records)
}

#[derive(Deserialize)]
struct InvestorTypesRow {
    #[serde(rename = "PubDate", default)]
    published: Value,
    #[serde(rename = "StDate", default)]
    start: Value,
    #[serde(rename = "EnDate", default)]
    end: Value,
    #[serde(rename = "Section", default)]
    section: Value,
    #[serde(rename = "PropSell", default)]
    proprietary_sell: Value,
    #[serde(rename = "PropBuy", default)]
    proprietary_buy: Value,
    #[serde(rename = "PropTot", default)]
    proprietary_total: Value,
    #[serde(rename = "PropBal", default)]
    proprietary_balance: Value,
    #[serde(rename = "BrkSell", default)]
    brokerage_sell: Value,
    #[serde(rename = "BrkBuy", default)]
    brokerage_buy: Value,
    #[serde(rename = "BrkTot", default)]
    brokerage_total: Value,
    #[serde(rename = "BrkBal", default)]
    brokerage_balance: Value,
    #[serde(rename = "TotSell", default)]
    total_sell: Value,
    #[serde(rename = "TotBuy", default)]
    total_buy: Value,
    #[serde(rename = "TotTot", default)]
    total_total: Value,
    #[serde(rename = "TotBal", default)]
    total_balance: Value,
    #[serde(rename = "IndSell", default)]
    individuals_sell: Value,
    #[serde(rename = "IndBuy", default)]
    individuals_buy: Value,
    #[serde(rename = "IndTot", default)]
    individuals_total: Value,
    #[serde(rename = "IndBal", default)]
    individuals_balance: Value,
    #[serde(rename = "FrgnSell", default)]
    foreigners_sell: Value,
    #[serde(rename = "FrgnBuy", default)]
    foreigners_buy: Value,
    #[serde(rename = "FrgnTot", default)]
    foreigners_total: Value,
    #[serde(rename = "FrgnBal", default)]
    foreigners_balance: Value,
    #[serde(rename = "SecCoSell", default)]
    securities_cos_sell: Value,
    #[serde(rename = "SecCoBuy", default)]
    securities_cos_buy: Value,
    #[serde(rename = "SecCoTot", default)]
    securities_cos_total: Value,
    #[serde(rename = "SecCoBal", default)]
    securities_cos_balance: Value,
    #[serde(rename = "InvTrSell", default)]
    investment_trusts_sell: Value,
    #[serde(rename = "InvTrBuy", default)]
    investment_trusts_buy: Value,
    #[serde(rename = "InvTrTot", default)]
    investment_trusts_total: Value,
    #[serde(rename = "InvTrBal", default)]
    investment_trusts_balance: Value,
    #[serde(rename = "BusCoSell", default)]
    business_cos_sell: Value,
    #[serde(rename = "BusCoBuy", default)]
    business_cos_buy: Value,
    #[serde(rename = "BusCoTot", default)]
    business_cos_total: Value,
    #[serde(rename = "BusCoBal", default)]
    business_cos_balance: Value,
    #[serde(rename = "OthCoSell", default)]
    other_cos_sell: Value,
    #[serde(rename = "OthCoBuy", default)]
    other_cos_buy: Value,
    #[serde(rename = "OthCoTot", default)]
    other_cos_total: Value,
    #[serde(rename = "OthCoBal", default)]
    other_cos_balance: Value,
    #[serde(rename = "InsCoSell", default)]
    insurance_cos_sell: Value,
    #[serde(rename = "InsCoBuy", default)]
    insurance_cos_buy: Value,
    #[serde(rename = "InsCoTot", default)]
    insurance_cos_total: Value,
    #[serde(rename = "InsCoBal", default)]
    insurance_cos_balance: Value,
    #[serde(rename = "BankSell", default)]
    banks_sell: Value,
    #[serde(rename = "BankBuy", default)]
    banks_buy: Value,
    #[serde(rename = "BankTot", default)]
    banks_total: Value,
    #[serde(rename = "BankBal", default)]
    banks_balance: Value,
    #[serde(rename = "TrstBnkSell", default)]
    trust_banks_sell: Value,
    #[serde(rename = "TrstBnkBuy", default)]
    trust_banks_buy: Value,
    #[serde(rename = "TrstBnkTot", default)]
    trust_banks_total: Value,
    #[serde(rename = "TrstBnkBal", default)]
    trust_banks_balance: Value,
    #[serde(rename = "OthFinSell", default)]
    other_financials_sell: Value,
    #[serde(rename = "OthFinBuy", default)]
    other_financials_buy: Value,
    #[serde(rename = "OthFinTot", default)]
    other_financials_total: Value,
    #[serde(rename = "OthFinBal", default)]
    other_financials_balance: Value,
}

impl InvestorTypesRow {
    /// The values of [`crate::INVESTOR_TYPES_FIELDS`], in that order.
    fn numbers(&self) -> [&Value; 52] {
        [
            &self.proprietary_sell,
            &self.proprietary_buy,
            &self.proprietary_total,
            &self.proprietary_balance,
            &self.brokerage_sell,
            &self.brokerage_buy,
            &self.brokerage_total,
            &self.brokerage_balance,
            &self.total_sell,
            &self.total_buy,
            &self.total_total,
            &self.total_balance,
            &self.individuals_sell,
            &self.individuals_buy,
            &self.individuals_total,
            &self.individuals_balance,
            &self.foreigners_sell,
            &self.foreigners_buy,
            &self.foreigners_total,
            &self.foreigners_balance,
            &self.securities_cos_sell,
            &self.securities_cos_buy,
            &self.securities_cos_total,
            &self.securities_cos_balance,
            &self.investment_trusts_sell,
            &self.investment_trusts_buy,
            &self.investment_trusts_total,
            &self.investment_trusts_balance,
            &self.business_cos_sell,
            &self.business_cos_buy,
            &self.business_cos_total,
            &self.business_cos_balance,
            &self.other_cos_sell,
            &self.other_cos_buy,
            &self.other_cos_total,
            &self.other_cos_balance,
            &self.insurance_cos_sell,
            &self.insurance_cos_buy,
            &self.insurance_cos_total,
            &self.insurance_cos_balance,
            &self.banks_sell,
            &self.banks_buy,
            &self.banks_total,
            &self.banks_balance,
            &self.trust_banks_sell,
            &self.trust_banks_buy,
            &self.trust_banks_total,
            &self.trust_banks_balance,
            &self.other_financials_sell,
            &self.other_financials_buy,
            &self.other_financials_total,
            &self.other_financials_balance,
        ]
    }
}

/// One row of `equities/investor-types`: a market section's week, as published on a day.
pub(crate) struct InvestorTypesRecord {
    pub section: String,
    pub published: Date,
    pub start: Date,
    pub end: Date,
    /// The values of [`crate::INVESTOR_TYPES_FIELDS`] (thousands of yen), in that order.
    pub values: Vec<Option<f64>>,
}

/// Validates one `equities/investor-types` response body (docs/spec/data.md §4.26): per row
/// the section (letters and digits), the week (`StDate` to `EnDate`) and the day published
/// (not before the week's last day), and each amount as a finite number, a string holding
/// one, or absent (a balance may be negative). A week published again (a correction) is
/// another row: the same section and week under a later `PubDate`.
pub(crate) fn investor_types(body: &[u8]) -> Result<Vec<InvestorTypesRecord>, Rejection> {
    let invalid = Rejection::JquantsInvalidResponse;
    let rows: Vec<InvestorTypesRow> = rows(body)?;
    let mut records = Vec::with_capacity(rows.len());
    for row in &rows {
        let section = row
            .section
            .as_str()
            .filter(|s| {
                !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_alphanumeric())
            })
            .ok_or(invalid)?;
        let published = date_field(&row.published, invalid)?;
        let start = date_field(&row.start, invalid)?;
        let end = date_field(&row.end, invalid)?;
        if start > end || end > published {
            return Err(invalid);
        }
        let values = row
            .numbers()
            .iter()
            .map(|value| lenient_number(value, invalid))
            .collect::<Result<Vec<_>, _>>()?;
        records.push(InvestorTypesRecord {
            section: section.to_owned(),
            published,
            start,
            end,
            values,
        });
    }
    Ok(records)
}

/// One row of the timely disclosures' list (docs/spec/data.md §4.27): one disclosure of an
/// issuer, as the source lists it now.
pub(crate) struct DisclosureRecord {
    pub instrument_id: String,
    pub number: String,
    pub revision: Option<i64>,
    pub status: DisclosureStatus,
    pub title: String,
    pub items: Vec<String>,
    pub docs: Vec<String>,
    pub date: Date,
    /// Minutes after midnight, JST; `None` when the source gives no time.
    pub minute: Option<u32>,
}

/// What the source says of a disclosure: new, revised (the same number again with new
/// content) or deleted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DisclosureStatus {
    New,
    Revision,
    Delete,
}

impl DisclosureStatus {
    pub(crate) fn name(self) -> &'static str {
        match self {
            DisclosureStatus::New => "new",
            DisclosureStatus::Revision => "revision",
            DisclosureStatus::Delete => "delete",
        }
    }
}

#[derive(Deserialize)]
struct DisclosureRow {
    #[serde(rename = "DiscNo", default)]
    number: Value,
    #[serde(rename = "Code", default)]
    code: Value,
    #[serde(rename = "DiscDate", default)]
    date: Value,
    #[serde(rename = "DiscTime", default)]
    time: Value,
    #[serde(rename = "Title", default)]
    title: Value,
    #[serde(rename = "DiscStatus", default)]
    status: Value,
    #[serde(rename = "RevNo", default)]
    revision: Value,
    #[serde(rename = "DiscItems", default)]
    items: Value,
    #[serde(rename = "Docs", default)]
    docs: Value,
}

/// A list of words given as an array of strings, one string with commas, or absent.
fn word_list(value: &Value, invalid: Rejection) -> Result<Vec<String>, Rejection> {
    let words: Vec<&str> = match value {
        Value::Null => Vec::new(),
        Value::String(text) => text.split(',').collect(),
        Value::Array(all) => all
            .iter()
            .map(|one| one.as_str().ok_or(invalid))
            .collect::<Result<_, _>>()?,
        _ => return Err(invalid),
    };
    words
        .into_iter()
        .map(str::trim)
        .filter(|word| !word.is_empty())
        .map(|word| {
            // A code of a list: letters, digits and `_`, so that a list of them joins by `,`.
            if word.len() <= 32
                && word
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                Ok(word.to_owned())
            } else {
                Err(invalid)
            }
        })
        .collect()
}

/// Validates one response body of the timely disclosures' list (docs/spec/data.md §4.27): per
/// row the issuer's code, the disclosure number (digits, once in the answer), the day and
/// the time (`HH:MM` or `HH:MM:SS` JST; absent stays absent), the title, the status (absent
/// or empty is new), the revision number (1 to 99 when given) and the lists of items and
/// documents. The form of the source's answer is not confirmed (no contract: the rows
/// are the documented items, read leniently); a row that does not fit rejects the answer.
pub(crate) fn disclosures(body: &[u8]) -> Result<Vec<DisclosureRecord>, Rejection> {
    let invalid = Rejection::JquantsInvalidResponse;
    let rows: Vec<DisclosureRow> = rows(body)?;
    let mut seen = HashSet::with_capacity(rows.len());
    let mut records = Vec::with_capacity(rows.len());
    for row in &rows {
        let (instrument_id, _) = code_field(&row.code)?;
        let number = row
            .number
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 18 && s.bytes().all(|b| b.is_ascii_digit()))
            .ok_or(invalid)?;
        if !seen.insert(number.to_owned()) {
            return Err(invalid);
        }
        let date = date_field(&row.date, invalid)?;
        let minute = match &row.time {
            Value::Null => None,
            Value::String(text) if text.is_empty() => None,
            Value::String(text) => {
                let parts: Vec<&str> = text.split(':').collect();
                let number = |s: &str| {
                    (s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()))
                        .then(|| s.parse::<u32>().ok())
                        .flatten()
                };
                let (hour, minute) = match parts.as_slice() {
                    [h, m] | [h, m, _] => (number(h), number(m)),
                    _ => (None, None),
                };
                let seconds_ok = parts
                    .get(2)
                    .is_none_or(|s| number(s).is_some_and(|s| s < 60));
                match (hour, minute) {
                    (Some(h), Some(m)) if h < 24 && m < 60 && seconds_ok => Some(h * 60 + m),
                    _ => return Err(invalid),
                }
            }
            _ => return Err(invalid),
        };
        let title = row
            .title
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 2000 && !s.contains('\0'))
            .ok_or(invalid)?;
        let status = match &row.status {
            Value::Null => DisclosureStatus::New,
            Value::String(text) => match text.as_str() {
                "" => DisclosureStatus::New,
                "revision" => DisclosureStatus::Revision,
                "delete" => DisclosureStatus::Delete,
                _ => return Err(invalid),
            },
            _ => return Err(invalid),
        };
        let revision = match &row.revision {
            Value::Null => None,
            Value::String(text) if text.is_empty() => None,
            other => match lenient_number(other, invalid)? {
                Some(x) if x.fract() == 0.0 && (1.0..=99.0).contains(&x) => Some(x as i64),
                _ => return Err(invalid),
            },
        };
        records.push(DisclosureRecord {
            instrument_id,
            number: number.to_owned(),
            revision,
            status,
            title: title.to_owned(),
            items: word_list(&row.items, invalid)?,
            docs: word_list(&row.docs, invalid)?,
            date,
            minute,
        });
    }
    Ok(records)
}

#[derive(Deserialize)]
struct MarginAlertSourceRow {
    #[serde(rename = "PubDate", default)]
    published: Value,
    #[serde(rename = "Code", default)]
    code: Value,
    #[serde(rename = "AppDate", default)]
    date: Value,
    #[serde(rename = "PubReason", default)]
    reasons: Value,
    #[serde(rename = "ShrtOut", default)]
    short: Value,
    #[serde(rename = "ShrtOutChg", default)]
    short_change: Value,
    #[serde(rename = "ShrtOutRatio", default)]
    short_ratio: Value,
    #[serde(rename = "LongOut", default)]
    long: Value,
    #[serde(rename = "LongOutChg", default)]
    long_change: Value,
    #[serde(rename = "LongOutRatio", default)]
    long_ratio: Value,
    #[serde(rename = "SLRatio", default)]
    short_long_ratio: Value,
    #[serde(rename = "ShrtNegOut", default)]
    short_negotiable: Value,
    #[serde(rename = "ShrtNegOutChg", default)]
    short_negotiable_change: Value,
    #[serde(rename = "ShrtStdOut", default)]
    short_standardized: Value,
    #[serde(rename = "ShrtStdOutChg", default)]
    short_standardized_change: Value,
    #[serde(rename = "LongNegOut", default)]
    long_negotiable: Value,
    #[serde(rename = "LongNegOutChg", default)]
    long_negotiable_change: Value,
    #[serde(rename = "LongStdOut", default)]
    long_standardized: Value,
    #[serde(rename = "LongStdOutChg", default)]
    long_standardized_change: Value,
    #[serde(rename = "TSEMrgnRegCls", default)]
    regulation: Value,
}

impl MarginAlertSourceRow {
    /// The values of [`crate::MARGIN_ALERT_NUMBERS`], in that order.
    fn numbers(&self) -> [&Value; 15] {
        [
            &self.short,
            &self.short_change,
            &self.short_ratio,
            &self.long,
            &self.long_change,
            &self.long_ratio,
            &self.short_long_ratio,
            &self.short_negotiable,
            &self.short_negotiable_change,
            &self.short_standardized,
            &self.short_standardized_change,
            &self.long_negotiable,
            &self.long_negotiable_change,
            &self.long_standardized,
            &self.long_standardized_change,
        ]
    }
}

/// One row of `markets/margin-alert`.
pub(crate) struct MarginAlertRecord {
    pub instrument_id: String,
    pub published: Date,
    /// The day the balance is of (申込日).
    pub date: Date,
    pub row: crate::MarginAlertRow,
}

/// A number of `markets/margin-alert`: as [`lenient_number`], and `"-"` (no publication the
/// day before) and `"*"` (not told for the product) are none.
fn alert_number(value: &Value) -> Result<Option<f64>, Rejection> {
    match value.as_str() {
        Some("-" | "*") => Ok(None),
        _ => lenient_number(value, Rejection::JquantsInvalidResponse),
    }
}

/// The bits of [`crate::MARGIN_ALERT_REASONS`] of a `PubReason`: a key is set by `"1"` or
/// 1 and not by `"0"`, 0 or its absence (the published pages show both spellings); absent
/// or null `PubReason` sets none.
fn alert_reasons(value: &Value) -> Result<u8, Rejection> {
    let map = match value {
        Value::Null => return Ok(0),
        Value::Object(map) => map,
        _ => return Err(Rejection::JquantsInvalidResponse),
    };
    let mut bits = 0;
    for (bit, name) in crate::MARGIN_ALERT_REASONS.iter().enumerate() {
        let set = match map.get(*name) {
            None | Some(Value::Null) => false,
            Some(Value::String(text)) if text == "0" => false,
            Some(Value::String(text)) if text == "1" => true,
            Some(Value::Number(number)) if number.as_u64() == Some(0) => false,
            Some(Value::Number(number)) if number.as_u64() == Some(1) => true,
            Some(_) => return Err(Rejection::JquantsInvalidResponse),
        };
        bits |= u8::from(set) << bit;
    }
    Ok(bits)
}

/// Validates one `markets/margin-alert` response body: per instrument, day published and
/// day of the balance (once; the balance's day is not after the day published), the reasons
/// ([`alert_reasons`]), the regulation class as a text and the numbers ([`alert_number`];
/// the balances and ratios are not negative, the changes may be).
pub(crate) fn margin_alert(body: &[u8]) -> Result<Vec<MarginAlertRecord>, Rejection> {
    let rows: Vec<MarginAlertSourceRow> = rows(body)?;
    let mut keys = HashSet::with_capacity(rows.len());
    let mut records = Vec::with_capacity(rows.len());
    for row in &rows {
        let (instrument_id, _) = code_field(&row.code)?;
        let published = date_field(&row.published, Rejection::JquantsInvalidResponse)?;
        let date = date_field(&row.date, Rejection::JquantsInvalidResponse)?;
        if date > published {
            return Err(Rejection::JquantsInvalidResponse);
        }
        let mut numbers = [None; 15];
        for ((slot, value), name) in numbers
            .iter_mut()
            .zip(row.numbers())
            .zip(crate::MARGIN_ALERT_NUMBERS)
        {
            *slot = alert_number(value)?;
            if !name.ends_with("_change") && slot.is_some_and(|x| x < 0.0) {
                return Err(Rejection::JquantsInvalidResponse);
            }
        }
        if !keys.insert((instrument_id.clone(), published, date)) {
            return Err(Rejection::JquantsInvalidResponse);
        }
        records.push(MarginAlertRecord {
            instrument_id,
            published,
            date,
            row: crate::MarginAlertRow {
                reasons: alert_reasons(&row.reasons)?,
                regulation: text_or_none(&row.regulation)?,
                numbers,
            },
        });
    }
    Ok(records)
}

#[derive(Deserialize)]
struct IndexBarRow {
    #[serde(rename = "Date", default)]
    date: Value,
    #[serde(rename = "Code", default)]
    code: Value,
    #[serde(rename = "O", default)]
    open: Value,
    #[serde(rename = "H", default)]
    high: Value,
    #[serde(rename = "L", default)]
    low: Value,
    #[serde(rename = "C", default)]
    close: Value,
}

/// One row of `indices/bars/daily`: the day, the index's code as a number
/// ([`index_code`]), and the prices of [`crate::INDEX_BAR_PRICES`].
pub(crate) type IndexBarRecord = (Date, u32, [Option<f64>; 4]);

/// The number an index's code stands for in `index_bars`: its four characters (digits and
/// `A` to `F`) read as a hexadecimal number, so that `0000` is 0 and `002A` is 42 and the
/// code is `{:04X}` of the number again. `None` for another spelling.
pub fn index_code(code: &str) -> Option<u32> {
    let spelled = code.len() == 4
        && code
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b));
    spelled
        .then(|| u32::from_str_radix(code, 16).ok())
        .flatten()
}

/// Validates one `indices/bars/daily` response body: per day and index (once), four
/// positive finite prices or nulls (an index told by its close alone has no open, high and
/// low).
pub(crate) fn index_bars(body: &[u8]) -> Result<Vec<IndexBarRecord>, Rejection> {
    let rows: Vec<IndexBarRow> = rows(body)?;
    let mut keys = HashSet::with_capacity(rows.len());
    let mut records = Vec::with_capacity(rows.len());
    for row in &rows {
        let date = date_field(&row.date, Rejection::JquantsInvalidResponse)?;
        let index = row
            .code
            .as_str()
            .and_then(index_code)
            .ok_or(Rejection::JquantsInvalidResponse)?;
        let mut prices = [None; 4];
        for (slot, value) in prices
            .iter_mut()
            .zip([&row.open, &row.high, &row.low, &row.close])
        {
            *slot = lenient_number(value, Rejection::JquantsInvalidResponse)?;
            if slot.is_some_and(|x| x <= 0.0) {
                return Err(Rejection::JquantsInvalidResponse);
            }
        }
        if !keys.insert((date, index)) {
            return Err(Rejection::JquantsInvalidResponse);
        }
        records.push((date, index, prices));
    }
    Ok(records)
}

#[derive(Deserialize)]
struct CalendarRow {
    #[serde(rename = "Date", default)]
    date: Value,
    #[serde(rename = "HolDiv", default)]
    division: Value,
}

/// Validates one `markets/calendar` response body for the requested inclusive range.
/// Every day of the range must be present exactly once with `HolDiv` in `"0"`..`"3"`.
pub(crate) fn calendar(body: &[u8], from: Date, to: Date) -> Result<Vec<(Date, u8)>, Rejection> {
    if from > to {
        return Err(Rejection::JquantsCalendarInvalid);
    }
    let rows: Vec<CalendarRow> = rows(body).map_err(|_| Rejection::JquantsCalendarInvalid)?;
    let mut days: Vec<(Date, u8)> = Vec::with_capacity(rows.len());
    for row in &rows {
        let date = date_field(&row.date, Rejection::JquantsCalendarInvalid)?;
        let division = match row.division.as_str() {
            Some("0") => 0,
            Some("1") => 1,
            Some("2") => 2,
            Some("3") => 3,
            _ => return Err(Rejection::JquantsCalendarInvalid),
        };
        if date < from || date > to {
            return Err(Rejection::JquantsCalendarInvalid);
        }
        days.push((date, division));
    }
    days.sort_unstable_by_key(|(date, _)| *date);
    if days.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(Rejection::JquantsCalendarInvalid);
    }
    if days.len() != (to.0 - from.0 + 1) as usize {
        return Err(Rejection::JquantsCalendarPartial);
    }
    Ok(days)
}

/// The reported figures of one `fins/summary` disclosure (yen; EPS in yen per share):
/// net sales, operating profit, profit attributable to owners of the parent, EPS.
pub(crate) type Figures = [Option<f64>; 4];

/// The results a financial-statements disclosure reports: the period (`CurPerType`, e.g.
/// `1Q`, `FY`), the end of its fiscal year (`CurFYEn`) and the cumulative figures; and what
/// the statement says of itself: the accounting standard and whether it is consolidated (both
/// from `DocType`, [`doc_type`]; `None` where it does not say) and its `DiscNo` as a number.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Results {
    pub period: String,
    pub fy_end: Date,
    pub figures: Figures,
    pub standard: Option<u8>,
    pub consolidated: Option<bool>,
    pub statement_no: Option<f64>,
}

/// The accounting standard (1 to 6 of [`crate::FINS_STANDARDS`]) and whether a statement is
/// consolidated, as `DocType` says: `{FY,1Q,2Q,3Q,OtherPeriod}FinancialStatements_
/// {Consolidated,NonConsolidated}_{JP,US,JMIS,IFRS,Foreign}` and
/// `FYFinancialStatements_Consolidated_REIT`. A part that is not one of those is `None`:
/// it is not guessed.
fn doc_type(text: &str) -> (Option<u8>, Option<bool>) {
    let mut parts = text.split('_').skip(1);
    let consolidated = match parts.next() {
        Some("Consolidated") => Some(true),
        Some("NonConsolidated") => Some(false),
        _ => None,
    };
    let standard = parts
        .next()
        .and_then(|name| crate::FINS_STANDARDS.iter().position(|s| *s == name))
        .and_then(|at| u8::try_from(at + 1).ok());
    (standard, consolidated)
}

/// The company's forecast a disclosure states for one fiscal year (its end), the same
/// figures as [`Results`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Forecast {
    pub fy_end: Date,
    pub figures: Figures,
}

/// The financial position and the dividend a financial-statements disclosure states
/// (consolidated): equity (`ShEq`, the equity of the owners of the parent; J-Quants `Eq` is the
/// net assets, which also hold non-controlling interests, and is not read) and total assets
/// (`TA`) in yen, book value per share (`BPS`)
/// and the dividend of the year (`DivAnn`) in yen per share; then the cash flows from
/// operating, investing and financing activities (`CFO`, `CFI`, `CFF`) and the cash and cash
/// equivalents at the end of the period (`CashEq`) in yen. Each is `None` when the
/// disclosure does not state it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Position {
    pub equity: Option<f64>,
    pub assets: Option<f64>,
    pub bps: Option<f64>,
    pub dividend: Option<f64>,
    pub cash_flows: [Option<f64>; crate::FINS_CASH_FLOW_COUNT],
}

/// One `fins/summary` disclosure: its TDnet time (JST, minutes after midnight; `None` when
/// the source gives none), its disclosure number, and the results, financial position and
/// forecast it states. `forecast_dividend` is the dividend per share forecast for a year
/// (`NxFDivAnn` when stated, else `FDivAnn`), which a dividend forecast revision states
/// without any earnings forecast.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Disclosure {
    pub instrument_id: String,
    pub date: Date,
    pub minute: Option<u16>,
    pub number: String,
    pub results: Option<Results>,
    pub position: Position,
    pub forecast: Option<Forecast>,
    pub forecast_dividend: Option<f64>,
    /// An `fins/earnings-date` row instead of a disclosure (it states no results or forecast).
    pub schedule: Option<Schedule>,
}

/// The minute of the day (JST) from which a published `fins/earnings-date` row counts as
/// known: J-Quants updates the endpoint around 10:05 (docs/spec/data.md §4.12), well before
/// the close, so a row published on a session can be read by that day's judgment.
pub(crate) const SCHEDULE_MINUTE: u16 = 10 * 60 + 5;

/// One `fins/earnings-date` row: the date a company announced for its next results of fiscal
/// quarter `slot` (0 = 1Q, 1 = 2Q, 2 = 3Q, 3 = FY), as of the row's publication date. `date`
/// is `None` when the company states it as undecided (`SchDate` empty).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Schedule {
    pub slot: usize,
    pub date: Option<i32>,
}

/// The `FQName` values of `fins/earnings-date`, in the order of [`Schedule::slot`].
pub(crate) const SCHEDULE_QUARTERS: [&str; 4] = ["1Q", "2Q", "3Q", "FY"];

#[derive(Deserialize)]
struct EarningsDateRow {
    #[serde(rename = "Code", default)]
    code: Value,
    #[serde(rename = "PubDate", default)]
    published: Value,
    #[serde(rename = "SchDate", default)]
    scheduled: Value,
    #[serde(rename = "FQName", default)]
    quarter: Value,
}

/// Validates one `fins/earnings-date` response body (a schedule row of J-Quants: the
/// announcement date of one fiscal quarter, as published on `PubDate`) and gives each row as
/// a [`Disclosure`] that states a schedule only. `SchDate` as an empty string is undecided; a missing, null or non-date
/// `SchDate` rejects the whole response (an absent date must not read as undecided); a quarter
/// other than 1Q, 2Q, 3Q and FY is rejected. The `number` orders the rows of one day by
/// quarter and then by the date, so that the latest of two rows of the same quarter and day
/// is the one with the later date.
pub(crate) fn earnings_dates(body: &[u8]) -> Result<Vec<Disclosure>, Rejection> {
    let rows: Vec<EarningsDateRow> = rows(body)?;
    let mut disclosures = Vec::with_capacity(rows.len());
    for row in &rows {
        let (instrument_id, _) = code_field(&row.code)?;
        let date = date_field(&row.published, Rejection::JquantsInvalidResponse)?;
        let scheduled = match &row.scheduled {
            Value::String(text) if text.is_empty() => None,
            Value::String(text) => Some(
                Date::parse(text)
                    .ok_or(Rejection::JquantsInvalidResponse)?
                    .0,
            ),
            // A missing or null `SchDate` is not "undecided": reading it so would silently
            // clear a date the company had announced.
            _ => return Err(Rejection::JquantsInvalidResponse),
        };
        let quarter = row
            .quarter
            .as_str()
            .and_then(|q| SCHEDULE_QUARTERS.iter().position(|name| *name == q))
            .ok_or(Rejection::JquantsInvalidResponse)?;
        disclosures.push(Disclosure {
            instrument_id,
            date,
            minute: Some(SCHEDULE_MINUTE),
            number: format!("{quarter}:{:010}", scheduled.map_or(0, |d| d + 1_000_000)),
            results: None,
            position: Position::default(),
            forecast: None,
            forecast_dividend: None,
            schedule: Some(Schedule {
                slot: quarter,
                date: scheduled,
            }),
        });
    }
    Ok(disclosures)
}

#[derive(Deserialize)]
struct SummaryRow {
    #[serde(rename = "Code", default)]
    code: Value,
    #[serde(rename = "DiscDate", default)]
    date: Value,
    #[serde(rename = "DiscTime", default)]
    time: Value,
    #[serde(rename = "DiscNo", default)]
    number: Value,
    #[serde(rename = "DocType", default)]
    doc_type: Value,
    #[serde(rename = "CurPerType", default)]
    period: Value,
    #[serde(rename = "CurFYEn", default)]
    fy_end: Value,
    #[serde(rename = "NxtFYEn", default)]
    next_fy_end: Value,
    #[serde(rename = "Sales", default)]
    sales: Value,
    #[serde(rename = "OP", default)]
    op: Value,
    #[serde(rename = "NP", default)]
    np: Value,
    #[serde(rename = "EPS", default)]
    eps: Value,
    #[serde(rename = "FSales", default)]
    f_sales: Value,
    #[serde(rename = "FOP", default)]
    f_op: Value,
    #[serde(rename = "FNP", default)]
    f_np: Value,
    #[serde(rename = "FEPS", default)]
    f_eps: Value,
    #[serde(rename = "NxFSales", default)]
    nx_sales: Value,
    #[serde(rename = "NxFOP", default)]
    nx_op: Value,
    // The source spells this one `NxFNp` (lower-case `p`), unlike `NP` and `FNP`.
    #[serde(rename = "NxFNp", default)]
    nx_np: Value,
    #[serde(rename = "NxFEPS", default)]
    nx_eps: Value,
    #[serde(rename = "ShEq", default)]
    equity: Value,
    #[serde(rename = "TA", default)]
    assets: Value,
    #[serde(rename = "BPS", default)]
    bps: Value,
    #[serde(rename = "DivAnn", default)]
    dividend: Value,
    #[serde(rename = "FDivAnn", default)]
    f_dividend: Value,
    #[serde(rename = "NxFDivAnn", default)]
    nx_dividend: Value,
    #[serde(rename = "CFO", default)]
    cfo: Value,
    #[serde(rename = "CFI", default)]
    cfi: Value,
    #[serde(rename = "CFF", default)]
    cff: Value,
    #[serde(rename = "CashEq", default)]
    cash_eq: Value,
}

/// A text field of `fins/summary` (every field is a string; `""` and a missing field mean
/// that the disclosure states nothing).
fn summary_text(value: &Value) -> Result<Option<&str>, Rejection> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) if text.is_empty() => Ok(None),
        Value::String(text) => Ok(Some(text)),
        _ => Err(Rejection::JquantsInvalidFinancials),
    }
}

fn summary_numbers<const N: usize>(values: [&Value; N]) -> Result<[Option<f64>; N], Rejection> {
    let mut numbers = [None; N];
    for (slot, value) in numbers.iter_mut().zip(values) {
        *slot = lenient_number(value, Rejection::JquantsInvalidFinancials)?;
    }
    Ok(numbers)
}

fn summary_figures(values: [&Value; 4]) -> Result<Figures, Rejection> {
    summary_numbers(values)
}

fn summary_date(value: &Value) -> Result<Option<Date>, Rejection> {
    summary_text(value)?
        .map(|text| Date::parse(text).ok_or(Rejection::JquantsInvalidFinancials))
        .transpose()
}

/// `HH:MM` or `HH:MM:SS` as minutes after midnight.
fn summary_minute(value: &Value) -> Result<Option<u16>, Rejection> {
    let Some(text) = summary_text(value)? else {
        return Ok(None);
    };
    let mut parts = text.split(':');
    let mut part = |max: u16| {
        parts
            .next()
            .filter(|p| p.len() == 2)
            .and_then(|p| p.parse::<u16>().ok())
            .filter(|v| *v <= max)
            .ok_or(Rejection::JquantsInvalidFinancials)
    };
    let (hour, minute) = (part(23)?, part(59)?);
    if let Some(second) = parts.next()
        && (second.len() != 2 || second.parse::<u16>().map_or(true, |s| s > 59))
    {
        return Err(Rejection::JquantsInvalidFinancials);
    }
    if parts.next().is_some() {
        return Err(Rejection::JquantsInvalidFinancials);
    }
    Ok(Some(hour * 60 + minute))
}

/// Validates one `fins/summary` response body. A financial-statements disclosure
/// (`DocType` containing `FinancialStatements`) with a period and a fiscal year end gives
/// [`Results`]. The forecast is the next fiscal year's (`NxF*`, which a full-year report
/// states instead of `F*`) when any of those is stated with `NxtFYEn`, otherwise the current
/// fiscal year's (`F*` with `CurFYEn`). Figures are the consolidated ones when the company
/// reports them (J-Quants puts the non-consolidated ones in the `NC*` fields, not read here).
pub(crate) fn fins_summary(body: &[u8]) -> Result<Vec<Disclosure>, Rejection> {
    let rows: Vec<SummaryRow> = rows(body)?;
    let mut numbers = HashSet::with_capacity(rows.len());
    let mut disclosures = Vec::with_capacity(rows.len());
    for row in &rows {
        let (instrument_id, _) = code_field(&row.code)?;
        let date = date_field(&row.date, Rejection::JquantsInvalidFinancials)?;
        let number = summary_text(&row.number)?
            .ok_or(Rejection::JquantsInvalidFinancials)?
            .to_owned();
        if !numbers.insert(number.clone()) {
            return Err(Rejection::JquantsInvalidResponse);
        }
        let statements =
            summary_text(&row.doc_type)?.is_some_and(|t| t.contains("FinancialStatements"));
        let fy_end = summary_date(&row.fy_end)?;
        let figures = summary_figures([&row.sales, &row.op, &row.np, &row.eps])?;
        let results = match (statements, summary_text(&row.period)?, fy_end) {
            (true, Some(period), Some(fy_end)) => {
                let (standard, consolidated) =
                    doc_type(summary_text(&row.doc_type)?.unwrap_or_default());
                Some(Results {
                    period: period.to_owned(),
                    fy_end,
                    figures,
                    standard,
                    consolidated,
                    // `DiscNo` is 14 digits: exact in an f64, and later is larger.
                    statement_no: number
                        .bytes()
                        .all(|b| b.is_ascii_digit())
                        .then(|| number.parse().ok())
                        .flatten(),
                })
            }
            _ => None,
        };
        let next = summary_figures([&row.nx_sales, &row.nx_op, &row.nx_np, &row.nx_eps])?;
        let current = summary_figures([&row.f_sales, &row.f_op, &row.f_np, &row.f_eps])?;
        let position = if statements {
            let [equity, assets, bps, dividend] =
                summary_numbers([&row.equity, &row.assets, &row.bps, &row.dividend])?;
            Position {
                equity,
                assets,
                bps,
                dividend,
                cash_flows: summary_numbers([&row.cfo, &row.cfi, &row.cff, &row.cash_eq])?,
            }
        } else {
            Position::default()
        };
        let [f_dividend, nx_dividend] = summary_numbers([&row.f_dividend, &row.nx_dividend])?;
        let stated = |figures: &Figures| figures.iter().any(Option::is_some);
        let forecast = match (summary_date(&row.next_fy_end)?, fy_end) {
            (Some(fy_end), _) if stated(&next) => Some(Forecast {
                fy_end,
                figures: next,
            }),
            (_, Some(fy_end)) if stated(&current) => Some(Forecast {
                fy_end,
                figures: current,
            }),
            _ => None,
        };
        disclosures.push(Disclosure {
            instrument_id,
            date,
            minute: summary_minute(&row.time)?,
            number,
            results,
            position,
            forecast,
            forecast_dividend: nx_dividend.or(f_dividend),
            schedule: None,
        });
    }
    Ok(disclosures)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_document_type_of_a_statement_says_its_standard_and_whether_it_is_consolidated() {
        for (text, expected) in [
            (
                "FYFinancialStatements_Consolidated_JP",
                (Some(1), Some(true)),
            ),
            (
                "1QFinancialStatements_NonConsolidated_US",
                (Some(2), Some(false)),
            ),
            (
                "2QFinancialStatements_Consolidated_JMIS",
                (Some(3), Some(true)),
            ),
            (
                "3QFinancialStatements_Consolidated_IFRS",
                (Some(4), Some(true)),
            ),
            (
                "OtherPeriodFinancialStatements_NonConsolidated_Foreign",
                (Some(5), Some(false)),
            ),
            (
                "FYFinancialStatements_Consolidated_REIT",
                (Some(6), Some(true)),
            ),
            // A part that is none of those is not guessed.
            (
                "FYFinancialStatements_Consolidated_Other",
                (None, Some(true)),
            ),
            ("FYFinancialStatements_Mixed_JP", (Some(1), None)),
            ("FYFinancialStatements", (None, None)),
        ] {
            assert_eq!(doc_type(text), expected, "{text}");
        }
        // Through a response: the number is the `DiscNo` read as it is.
        let body = br#"{"data":[{"Code":"72030","DiscDate":"2024-04-25","DiscTime":"14:30","DiscNo":"20240425000123","DocType":"FYFinancialStatements_Consolidated_IFRS","CurPerType":"FY","CurFYEn":"2024-03-31","Sales":"1","OP":"1","NP":"1","EPS":"1"},
            {"Code":"72030","DiscDate":"2024-04-25","DiscTime":"15:00","DiscNo":"A1","DocType":"FYFinancialStatements_Consolidated_JP","CurPerType":"FY","CurFYEn":"2024-03-31"}]}"#;
        let results: Vec<Results> = fins_summary(body)
            .unwrap()
            .into_iter()
            .filter_map(|d| d.results)
            .collect();
        assert_eq!(
            (
                results[0].standard,
                results[0].consolidated,
                results[0].statement_no
            ),
            (Some(4), Some(true), Some(20_240_425_000_123.0))
        );
        assert_eq!(results[1].statement_no, None);
    }

    fn daily_body(rows: &str) -> Vec<u8> {
        format!(r#"{{"data":[{rows}]}}"#).into_bytes()
    }

    const PRICED: &str = r#"{"Date":"2024-01-04","Code":"13010","O":100.0,"H":110,"L":95.5,"C":101.0,"UL":"0","LL":"0","Vo":1200.0,"Va":121200.0,"AdjFactor":1.0,"AdjO":100.0,"AdjC":101.0}"#;

    /// A report with nothing before it writes `"-"` for the previous day and ratio and is
    /// read; a body that is not read is told by the field and how its value is spelled,
    /// never by the value (the values are the source's paid data).
    #[test]
    fn a_short_sale_report_tells_which_field_it_refuses_without_its_value() {
        let report = |change: &dyn Fn(&mut Value)| {
            let mut row = serde_json::json!({
                "DiscDate": "2024-08-01", "CalcDate": "2024-07-31", "Code": "13660",
                "SSName": "A", "DICName": "", "FundName": "",
                "ShrtPosToSO": 0.0053, "ShrtPosShares": 140000, "ShrtPosUnits": 1400,
                "PrevRptDate": "2024-07-22", "PrevRptRatio": 0.0043, "Notes": ""});
            change(&mut row);
            serde_json::json!({"data": [row]}).to_string().into_bytes()
        };
        let first = report(&|row| {
            row["PrevRptDate"] = "-".into();
            row["PrevRptRatio"] = "-".into();
        });
        let records = short_sale_report(&first).unwrap();
        assert_eq!(
            (records[0].row.previous, records[0].row.previous_ratio),
            (None, None)
        );
        assert_eq!(short_sale_report_refusal(&first), None);

        for (field, value, told) in [
            (
                "PrevRptDate",
                serde_json::json!("20240722"),
                "PrevRptDate is a string of 8 digits",
            ),
            (
                "PrevRptDate",
                serde_json::json!("2024/07/22"),
                "PrevRptDate is a string of 10 characters",
            ),
            (
                "PrevRptRatio",
                serde_json::json!("*"),
                "PrevRptRatio is a string of 1 character",
            ),
            (
                "ShrtPosToSO",
                serde_json::json!("-"),
                "ShrtPosToSO is a string of 1 character",
            ),
            (
                "ShrtPosShares",
                serde_json::json!(-100),
                "ShrtPosShares is a negative number",
            ),
            (
                "ShrtPosUnits",
                serde_json::json!("-1"),
                "ShrtPosUnits is a string holding a negative number",
            ),
            (
                "CalcDate",
                serde_json::json!("2024-08-02"),
                "CalcDate is after DiscDate",
            ),
            ("DiscDate", Value::Null, "DiscDate is null"),
            ("Code", serde_json::json!(13660), "Code is a number"),
            ("SSName", serde_json::json!(["A"]), "SSName is an array"),
            ("Notes", serde_json::json!(true), "Notes is a boolean"),
        ] {
            let body = report(&|row| row[field] = value.clone());
            assert!(short_sale_report(&body).is_err(), "{field}");
            assert_eq!(short_sale_report_refusal(&body).as_deref(), Some(told));
        }
        assert_eq!(
            short_sale_report_refusal(b"[]").as_deref(),
            Some("the body is not {data: [...]}")
        );
    }

    /// A list of timely disclosures (made-up ones) is read per row: the issuer's id, the number,
    /// the day and the minute (JST; absent stays absent), the status (absent is new), the
    /// revision number and the lists of items and documents, as an array or as one string.
    #[test]
    fn a_list_of_timely_disclosures_is_read_row_by_row() {
        let list = |rows: Vec<Value>| serde_json::json!({"data": rows}).to_string().into_bytes();
        let row = |change: &dyn Fn(&mut Value)| {
            let mut row = serde_json::json!({
                "DiscNo": "20990101000001", "Code": "99990", "Name": "Made-up Co.",
                "DiscDate": "2099-01-05", "DiscTime": "14:30", "Title": "A made-up statement",
                "DiscStatus": null, "RevNo": 1, "DiscItems": ["A1", "B2"], "Docs": "g,s"});
            change(&mut row);
            row
        };
        let records = disclosures(&list(vec![
            row(&|_| {}),
            row(&|r| {
                r["DiscNo"] = "20990101000002".into();
                r["DiscTime"] = Value::Null;
                r["DiscStatus"] = "revision".into();
                r["RevNo"] = "2".into();
                r["DiscItems"] = Value::Null;
                r["Docs"] = serde_json::json!([]);
            }),
            row(&|r| {
                r["DiscNo"] = "20990101000003".into();
                r["DiscTime"] = "09:05:00".into();
                r["DiscStatus"] = "delete".into();
                r["RevNo"] = Value::Null;
            }),
        ]))
        .unwrap();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0].instrument_id, "JP_9999");
        assert_eq!(records[0].minute, Some(14 * 60 + 30));
        assert_eq!(records[0].status, DisclosureStatus::New);
        assert_eq!(records[0].items, ["A1", "B2"]);
        assert_eq!(records[0].docs, ["g", "s"]);
        assert_eq!(records[1].minute, None);
        assert_eq!(records[1].status, DisclosureStatus::Revision);
        assert_eq!(records[1].revision, Some(2));
        assert!(records[1].items.is_empty() && records[1].docs.is_empty());
        assert_eq!(records[2].minute, Some(9 * 60 + 5));
        assert_eq!(records[2].status, DisclosureStatus::Delete);
        assert_eq!(records[2].revision, None);

        // A row that does not fit rejects the answer, and so does a number given twice.
        for (field, value) in [
            ("DiscNo", serde_json::json!("")),
            ("DiscNo", serde_json::json!("2099-1")),
            ("DiscDate", serde_json::json!("2099-13-01")),
            ("DiscTime", serde_json::json!("25:00")),
            ("DiscTime", serde_json::json!("14:3")),
            ("DiscTime", serde_json::json!(1430)),
            ("Title", serde_json::json!("")),
            ("DiscStatus", serde_json::json!("cancelled")),
            ("RevNo", serde_json::json!(0)),
            ("RevNo", serde_json::json!(100)),
            ("DiscItems", serde_json::json!(["a b"])),
            ("Docs", serde_json::json!(5)),
        ] {
            let body = list(vec![row(&|r| r[field] = value.clone())]);
            assert_eq!(
                disclosures(&body).err(),
                Some(Rejection::JquantsInvalidResponse),
                "{field}: {value}"
            );
        }
        let twice = list(vec![row(&|_| {}), row(&|_| {})]);
        assert!(disclosures(&twice).is_err());
        let code = list(vec![row(&|r| r["Code"] = "9999".into())]);
        assert_eq!(
            disclosures(&code).err(),
            Some(Rejection::JquantsInvalidInstrumentCode)
        );
    }

    /// A week of `equities/investor-types` is read with every amount in the source's order;
    /// a balance may be negative, an amount may be a string or absent, and a week that ends
    /// after the day it was published is not one.
    #[test]
    fn a_week_by_type_of_investor_is_read_in_the_order_of_its_fields() {
        let week = |change: &dyn Fn(&mut Value)| {
            let mut row = serde_json::json!({
                "PubDate": "2024-01-11", "StDate": "2024-01-04", "EnDate": "2024-01-05",
                "Section": "TSEPrime", "PropSell": 1.0, "FrgnBal": -12.5, "OthFinBal": "7"});
            change(&mut row);
            serde_json::json!({"data": [row]}).to_string().into_bytes()
        };
        let records = investor_types(&week(&|_| {})).unwrap();
        let value = |name: &str| {
            let at = crate::INVESTOR_TYPES_FIELDS
                .iter()
                .position(|n| *n == name)
                .unwrap();
            records[0].values[at]
        };
        assert_eq!(records[0].section, "TSEPrime");
        assert_eq!(records[0].values.len(), crate::INVESTOR_TYPES_FIELDS.len());
        assert_eq!(value("proprietary_sell"), Some(1.0));
        assert_eq!(value("foreigners_balance"), Some(-12.5));
        assert_eq!(value("other_financials_balance"), Some(7.0));
        assert_eq!(value("individuals_buy"), None);
        // The fields read are the values' names, section by section, in the source's order.
        let read = jquants_read_fields("equities/investor-types").unwrap();
        assert_eq!(read.len(), 4 + crate::INVESTOR_TYPES_FIELDS.len());
        assert_eq!((read[4], read[read.len() - 1]), ("PropSell", "OthFinBal"));

        for (field, value) in [
            ("Section", serde_json::json!("TSE Prime")),
            ("Section", Value::Null),
            ("PubDate", serde_json::json!("2024-01-04")),
            ("StDate", serde_json::json!("2024-01-08")),
            ("FrgnBuy", serde_json::json!("-")),
        ] {
            let body = week(&|row| row[field] = value.clone());
            assert_eq!(
                investor_types(&body).err(),
                Some(Rejection::JquantsInvalidResponse),
                "{field}"
            );
        }
    }

    #[test]
    fn instrument_id_drops_trailing_zero_only() {
        assert_eq!(instrument_id("13010").unwrap(), "JP_1301");
        assert_eq!(instrument_id("13015").unwrap(), "JP_13015");
        assert_eq!(instrument_id("130A0").unwrap(), "JP_130A");
        for code in ["1301", "130100", "1301A", "130a0", "13 10", ""] {
            assert_eq!(
                instrument_id(code),
                Err(Rejection::JquantsInvalidInstrumentCode),
                "{code}"
            );
        }
    }

    #[test]
    fn non_string_code_is_rejected() {
        let body = daily_body(&PRICED.replace(r#""13010""#, "13010"));
        assert_eq!(
            daily_bars(&body),
            Err(Rejection::JquantsInvalidInstrumentCode)
        );
    }

    #[test]
    fn priced_row_is_normalized() {
        let records = daily_bars(&daily_body(PRICED)).unwrap();
        assert_eq!(
            records,
            vec![DailyRecord {
                instrument_id: "JP_1301".into(),
                date: Date::parse("2024-01-04").unwrap(),
                ohlc: Some(Bar {
                    open: 100.0,
                    high: 110.0,
                    low: 95.5,
                    close: 101.0,
                    volume: Some(1200.0),
                    turnover: Some(121200.0),
                }),
                adjustment_factor: Some(1.0),
            }]
        );
    }

    #[test]
    fn all_null_and_partial_null_ohlc_become_source_null() {
        let all_null = r#"{"Date":"2024-01-04","Code":"72030","O":null,"H":null,"L":null,"C":null,"Vo":null,"AdjFactor":1.0}"#;
        let partial = r#"{"Date":"2024-01-04","Code":"67580","O":null,"H":10.0,"L":9.0,"C":9.5,"Vo":0,"AdjFactor":0.5}"#;
        let records = daily_bars(&daily_body(&format!("{PRICED},{all_null},{partial}"))).unwrap();
        assert!(records[0].ohlc.is_some());
        assert_eq!(records[1].ohlc, None);
        assert_eq!(records[1].adjustment_factor, Some(1.0));
        assert_eq!(records[2].ohlc, None);
        assert_eq!(records[2].adjustment_factor, Some(0.5));
    }

    #[test]
    fn missing_ohlc_fields_count_as_null() {
        let missing = r#"{"Date":"2024-01-04","Code":"72030","AdjFactor":1.0}"#;
        let records = daily_bars(&daily_body(&format!("{PRICED},{missing}"))).unwrap();
        assert_eq!(records[1].ohlc, None);
    }

    /// A field the answer leaves out is read as "not stated" (`None`), never as a zero or an empty text:
    /// the reader's own part of what `SourceFields` tells from the outside (data.md §2.2).
    #[test]
    fn a_field_left_out_of_a_row_reads_as_not_stated_never_as_zero() {
        let body = |rows: &str| format!(r#"{{"data":[{rows}]}}"#).into_bytes();
        let valuation = valuation(&body(r#"{"Code":"72030","Date":"2024-01-04"}"#)).unwrap();
        assert_eq!(valuation[0].market_cap, None);
        let topix = topix(&body(r#"{"Date":"2024-01-04"}"#)).unwrap();
        assert_eq!(topix[0].1, [None; 4]);
        let master = master(&body(r#"{"Code":"72030","Date":"2024-01-04"}"#)).unwrap();
        assert_eq!(
            [
                &master[0].name,
                &master[0].sector33_code,
                &master[0].sector33_name,
                &master[0].market_code,
                &master[0].product_category,
                &master[0].scale_category,
                &master[0].margin_code,
            ],
            [&None, &None, &None, &None, &None, &None, &None]
        );
        let daily = daily_bars(&daily_body(&format!(
            "{PRICED},{}",
            r#"{"Date":"2024-01-04","Code":"72030"}"#
        )))
        .unwrap();
        assert_eq!(daily[1].ohlc, None);
        assert_eq!(daily[1].adjustment_factor, None);
    }

    #[test]
    fn invalid_prices_are_rejected() {
        for bad in [r#""O":true"#, r#""O":"100""#, r#""O":[1]"#] {
            let row = PRICED.replace(r#""O":100.0"#, bad);
            assert_eq!(
                daily_bars(&daily_body(&row)),
                Err(Rejection::JquantsInvalidPrice),
                "{bad}"
            );
        }
        // A non-null invalid value is rejected even when another field is null.
        let row = PRICED
            .replace(r#""O":100.0"#, r#""O":null"#)
            .replace(r#""C":101.0"#, r#""C":false"#);
        assert_eq!(
            daily_bars(&daily_body(&format!(
                "{PRICED},{}",
                row.replace("13010", "13020")
            ))),
            Err(Rejection::JquantsInvalidPrice)
        );
    }

    #[test]
    fn out_of_range_number_is_not_accepted() {
        let row = PRICED.replace(r#""O":100.0"#, r#""O":1e400"#);
        assert!(daily_bars(&daily_body(&row)).is_err());
    }

    #[test]
    fn volume_must_be_non_negative_or_null() {
        let null_volume = PRICED.replace(r#""Vo":1200.0"#, r#""Vo":null"#);
        let records = daily_bars(&daily_body(&null_volume)).unwrap();
        assert_eq!(records[0].ohlc.unwrap().volume, None);
        for bad in [r#""Vo":-1"#, r#""Vo":"1""#, r#""Vo":true"#] {
            let row = PRICED.replace(r#""Vo":1200.0"#, bad);
            assert_eq!(
                daily_bars(&daily_body(&row)),
                Err(Rejection::JquantsInvalidVolume),
                "{bad}"
            );
        }
    }

    #[test]
    fn adjustment_factor_null_stays_null_and_invalid_is_rejected() {
        let null_factor = PRICED.replace(r#""AdjFactor":1.0"#, r#""AdjFactor":null"#);
        assert_eq!(
            daily_bars(&daily_body(&null_factor)).unwrap()[0].adjustment_factor,
            None
        );
        for bad in [
            r#""AdjFactor":0"#,
            r#""AdjFactor":-0.5"#,
            r#""AdjFactor":true"#,
            r#""AdjFactor":"0.5""#,
        ] {
            let row = PRICED.replace(r#""AdjFactor":1.0"#, bad);
            assert_eq!(
                daily_bars(&daily_body(&row)),
                Err(Rejection::JquantsInvalidAdjustmentFactor),
                "{bad}"
            );
        }
    }

    #[test]
    fn response_without_priced_rows_is_not_available() {
        let all_null = r#"{"Date":"2024-01-04","Code":"72030","O":null,"H":null,"L":null,"C":null,"Vo":null,"AdjFactor":1.0}"#;
        assert_eq!(
            daily_bars(&daily_body(all_null)),
            Err(Rejection::JquantsDailyNotAvailable)
        );
        assert_eq!(
            daily_bars(&daily_body("")),
            Err(Rejection::JquantsDailyNotAvailable)
        );
    }

    #[test]
    fn malformed_envelopes_are_rejected() {
        let duplicate = daily_body(&format!("{PRICED},{PRICED}"));
        let paged = format!(r#"{{"data":[{PRICED}],"pagination_key":"abc"}}"#).into_bytes();
        let bad_date = daily_body(&PRICED.replace("2024-01-04", "20240104"));
        for body in [
            duplicate,
            paged,
            bad_date,
            b"{}".to_vec(),
            b"[]".to_vec(),
            b"not json".to_vec(),
            br#"{"data":[1]}"#.to_vec(),
        ] {
            assert_eq!(
                daily_bars(&body),
                Err(Rejection::JquantsInvalidResponse),
                "{}",
                String::from_utf8_lossy(&body)
            );
        }
        let last_page = format!(r#"{{"data":[{PRICED}],"pagination_key":null}}"#).into_bytes();
        assert!(daily_bars(&last_page).is_ok());
    }

    #[test]
    fn master_keeps_used_fields() {
        let body = r#"{"data":[{"Date":"2024-01-04","Code":"13010","CoName":"極洋","CoNameEn":"KYOKUYO CO.,LTD.","S17":"1","S17Nm":"食品","S33":"0050","S33Nm":"水産・農林業","ScaleCat":"TOPIX Small 2","Mkt":"0111","MktNm":"プライム","Mrgn":"1","MrgnNm":"信用","ProdCat":null}]}"#;
        assert_eq!(
            master(body.as_bytes()).unwrap(),
            vec![MasterRecord {
                instrument_id: "JP_1301".into(),
                effective_from: Date::parse("2024-01-04").unwrap(),
                code: "13010".into(),
                name: Some("極洋".into()),
                sector33_code: Some("0050".into()),
                sector33_name: Some("水産・農林業".into()),
                market_code: Some("0111".into()),
                product_category: None,
                scale_category: Some("TOPIX Small 2".into()),
                margin_code: Some("1".into()),
            }]
        );
        let numeric_name = br#"{"data":[{"Date":"2024-01-04","Code":"13010","CoName":1}]}"#;
        assert_eq!(master(numeric_name), Err(Rejection::JquantsInvalidResponse));
        let bad_code = br#"{"data":[{"Date":"2024-01-04","Code":"1301"}]}"#;
        assert_eq!(
            master(bad_code),
            Err(Rejection::JquantsInvalidInstrumentCode)
        );
    }

    fn day(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    #[test]
    fn calendar_requires_every_day_once_with_valid_division() {
        let ok = br#"{"data":[{"Date":"2024-01-02","HolDiv":"0"},{"Date":"2024-01-01","HolDiv":"0"},{"Date":"2024-01-03","HolDiv":"3"},{"Date":"2024-01-04","HolDiv":"1"}]}"#;
        assert_eq!(
            calendar(ok, day("2024-01-01"), day("2024-01-04")).unwrap(),
            vec![
                (day("2024-01-01"), 0),
                (day("2024-01-02"), 0),
                (day("2024-01-03"), 3),
                (day("2024-01-04"), 1),
            ]
        );
        let partial =
            br#"{"data":[{"Date":"2024-01-01","HolDiv":"0"},{"Date":"2024-01-03","HolDiv":"1"}]}"#;
        assert_eq!(
            calendar(partial, day("2024-01-01"), day("2024-01-03")),
            Err(Rejection::JquantsCalendarPartial)
        );
        for invalid in [
            br#"{"data":[{"Date":"2024-01-01","HolDiv":"4"}]}"#.as_slice(),
            br#"{"data":[{"Date":"2024-01-01","HolDiv":1}]}"#,
            br#"{"data":[{"Date":"2024-01-01","HolDiv":"1"},{"Date":"2024-01-01","HolDiv":"1"}]}"#,
            br#"{"data":[{"Date":"2024-01-02","HolDiv":"1"}]}"#,
            br#"{"data":[{"Date":"2024-1-01","HolDiv":"1"}]}"#,
            b"{}",
        ] {
            assert_eq!(
                calendar(invalid, day("2024-01-01"), day("2024-01-01")),
                Err(Rejection::JquantsCalendarInvalid),
                "{}",
                String::from_utf8_lossy(invalid)
            );
        }
    }

    #[test]
    fn an_empty_schedule_date_is_undecided_and_a_missing_or_invalid_one_is_rejected() {
        let row = |sch: &str| {
            daily_body(&format!(
                r#"{{"Code":"13010","PubDate":"2026-11-05"{sch},"FQName":"FY"}}"#
            ))
        };
        let undecided = earnings_dates(&row(r#","SchDate":"""#)).unwrap();
        assert_eq!(undecided.len(), 1);
        assert_eq!(
            undecided[0].schedule,
            Some(Schedule {
                slot: 3,
                date: None
            })
        );
        let decided = earnings_dates(&row(r#","SchDate":"2026-12-10""#)).unwrap();
        assert_eq!(
            decided[0].schedule.and_then(|s| s.date),
            Some(Date::parse("2026-12-10").unwrap().0)
        );
        for invalid in [
            "",
            r#","SchDate":null"#,
            r#","SchDate":"abc""#,
            r#","SchDate":20261210"#,
        ] {
            assert_eq!(
                earnings_dates(&row(invalid)).map(|_| ()),
                Err(Rejection::JquantsInvalidResponse),
                "{invalid}"
            );
        }
        let unknown_quarter = daily_body(
            r#"{"Code":"13010","PubDate":"2026-11-05","SchDate":"2026-12-10","FQName":"Q9"}"#,
        );
        assert_eq!(
            earnings_dates(&unknown_quarter).map(|_| ()),
            Err(Rejection::JquantsInvalidResponse)
        );
    }
}
