//! `data.datasets` and `data.read` of Provider Spec 0.4 (docs/spec/provider.md §3.4, §4.8):
//! the data a provider declares outside the markets, and the observations of an answer.
//!
//! Nothing here knows a company or the Data Plane: the declaration is read as the facts it
//! states, and the consumer decides what it uses of them.

use serde_json::Value;

use crate::history::{Rate, Storable, storable};
use crate::time::parse_rfc3339_utc;

/// One `spec.data.datasets` entry: the facts as declared. What the provider left out is
/// absent here too.
#[derive(Clone, Debug, PartialEq)]
pub struct DataSet {
    pub id: String,
    pub shape: String,
    /// `schema_version`; 1 when not declared.
    pub schema_version: u32,
    pub title: Option<String>,
    pub description: Option<String>,
    /// `entity.kind` (`instrument`, `fx_pair`, `currency`, `market`, `custom`, …).
    pub entity_kind: Option<String>,
    pub entity_scheme: Option<String>,
    pub entity_class: Option<String>,
    /// `period.kind` (`date`, `time`).
    pub period_kind: Option<String>,
    pub period_zone: Option<String>,
    pub period_frequency: Option<String>,
    pub fields: Vec<Field>,
    /// `publication.stamped`: whether the rows carry `published_at`.
    pub stamped: bool,
    pub lag: Option<String>,
    /// `publication.availability`; `next_day` when not declared.
    pub availability: String,
    /// `storage.sealed` as declared; `None`: by the terms (see [`DataSet::sealed`]).
    pub sealed_declared: Option<bool>,
    /// `schedule.daily`.
    pub daily: bool,
    pub history_from: Option<String>,
    /// `access` of the dataset, else of `spec.data`.
    pub access: Option<String>,
    pub rate: Option<Rate>,
    pub storable: Storable,
}

/// One `fields` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    /// `type` as declared (`decimal`, `integer`, `string`, `boolean`, or one this build
    /// does not know).
    pub kind: String,
    pub unit: Option<String>,
    pub description: Option<String>,
}

impl DataSet {
    /// Whether the stored files are sealed: as declared, else sealed when storing is
    /// conditional.
    pub fn sealed(&self) -> bool {
        self.sealed_declared
            .unwrap_or(matches!(self.storable, Storable::Conditional(_)))
    }
}

/// Every dataset `spec.data` declares, in order. An entry without an `id` or a `shape` is
/// not a dataset and is left out.
pub fn datasets(spec: &Value) -> Vec<DataSet> {
    let data = &spec["data"];
    let mut out = Vec::new();
    for entry in data["datasets"].as_array().into_iter().flatten() {
        let (Some(id), Some(shape)) = (entry["id"].as_str(), entry["shape"].as_str()) else {
            continue;
        };
        let text = |value: &Value| value.as_str().map(str::to_owned);
        let first = |key: &str| {
            entry
                .get(key)
                .or_else(|| data.get(key))
                .and_then(Value::as_str)
        };
        let fields = entry["fields"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|field| {
                Some(Field {
                    name: field["name"].as_str()?.to_owned(),
                    kind: field["type"].as_str()?.to_owned(),
                    unit: text(&field["unit"]),
                    description: text(&field["description"]),
                })
            })
            .collect();
        out.push(DataSet {
            id: id.to_owned(),
            shape: shape.to_owned(),
            schema_version: entry["schema_version"]
                .as_u64()
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(1),
            title: text(&entry["title"]),
            description: text(&entry["description"]),
            entity_kind: text(&entry["entity"]["kind"]),
            entity_scheme: text(&entry["entity"]["scheme"]),
            entity_class: text(&entry["entity"]["class"]),
            period_kind: text(&entry["period"]["kind"]),
            period_zone: text(&entry["period"]["zone"]),
            period_frequency: text(&entry["period"]["frequency"]),
            fields,
            stamped: entry["publication"]["stamped"] == Value::Bool(true),
            lag: text(&entry["publication"]["lag"]),
            availability: text(&entry["publication"]["availability"])
                .unwrap_or_else(|| "next_day".to_owned()),
            sealed_declared: entry["storage"]["sealed"].as_bool(),
            daily: entry["schedule"]["daily"] == Value::Bool(true),
            history_from: text(&entry["history_from"]),
            access: first("access").map(str::to_owned),
            rate: first("rate_limit").and_then(Rate::parse),
            storable: storable(&[&entry["terms"], &data["terms"], &spec["terms"]]),
        });
    }
    out
}

/// The type of a field, as far as `data.read` reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Decimal,
    Integer,
    Text,
    Flag,
}

impl Kind {
    pub fn parse(name: &str) -> Option<Kind> {
        match name {
            "decimal" => Some(Kind::Decimal),
            "integer" => Some(Kind::Integer),
            "string" => Some(Kind::Text),
            "boolean" => Some(Kind::Flag),
            _ => None,
        }
    }
}

/// A value of an observation.
#[derive(Clone, Debug, PartialEq)]
pub enum Scalar {
    Decimal(f64),
    Integer(i64),
    Text(String),
    Flag(bool),
}

/// One row of a `data.read` answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub entity: String,
    /// Days since 1970-01-01 (a `date` period) or UTC microseconds (a `time` period).
    pub period: i64,
    pub period_end: Option<i64>,
    /// When the source says it published the row (UTC microseconds).
    pub published_at: Option<i64>,
    /// The declared fields in order; `None` where the row states no value.
    pub values: Vec<Option<Scalar>>,
}

/// One answer of `data.read`.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub rows: Vec<Observation>,
    pub next_cursor: Option<String>,
    /// Whether everything there is now was returned; an answer without `next_cursor` is
    /// complete.
    pub complete: bool,
}

/// An entity or a cursor is at most this long.
const NAME_BYTES: usize = 200;
const CURSOR_BYTES: usize = 4096;

/// A day (`YYYY-MM-DD`) as days since 1970-01-01.
pub fn day(text: &str) -> Option<i64> {
    (text.len() == 10)
        .then(|| parse_rfc3339_utc(&format!("{text}T00:00:00Z")))
        .flatten()
        .map(|seconds| seconds.div_euclid(86_400))
}

/// An instant (RFC 3339, UTC) as microseconds; the fraction beyond microseconds is cut.
pub fn micros(text: &str) -> Option<i64> {
    let seconds = parse_rfc3339_utc(text)?;
    let fraction = text
        .get(19..text.len() - 1)
        .and_then(|f| f.strip_prefix('.'))
        .unwrap_or("");
    let mut sub = 0;
    for i in 0..6 {
        sub = sub * 10
            + fraction
                .as_bytes()
                .get(i)
                .map_or(0, |b| i64::from(b - b'0'));
    }
    seconds.checked_mul(1_000_000)?.checked_add(sub)
}

fn decimal(text: &str) -> Option<f64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, part) = digits.split_once('.').unwrap_or((digits, "0"));
    let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (plain(whole) && plain(part))
        .then(|| text.parse::<f64>().ok())
        .flatten()
        .filter(|value| value.is_finite())
}

fn integer(text: &str) -> Option<i64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// The period asked of a call, in the unit of the dataset's period: `from <= period < to`.
pub type Asked = (Option<i64>, Option<i64>);

/// Reads the answer of a `data.read` for a dataset whose period is a day (`dated`) or an
/// instant and whose fields are `fields`. A row that is not what the declaration says is the
/// provider's fault and nothing of the answer is used.
pub fn page(
    answer: &Value,
    dated: bool,
    fields: &[(&str, Kind)],
    asked: Asked,
) -> Result<Page, String> {
    let rows = answer["rows"]
        .as_array()
        .ok_or_else(|| "the answer has no rows".to_owned())?;
    let when = |value: &Value, name: &str| -> Result<Option<i64>, String> {
        if value.is_null() {
            return Ok(None);
        }
        value
            .as_str()
            .and_then(if dated { day } else { micros })
            .map(Some)
            .ok_or_else(|| {
                format!(
                    "{name} is not {}",
                    if dated {
                        "a day (YYYY-MM-DD)"
                    } else {
                        "an instant (RFC 3339, UTC)"
                    }
                )
            })
    };
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let entity = row["entity"]
            .as_str()
            .filter(|e| !e.is_empty() && e.len() <= NAME_BYTES)
            .ok_or_else(|| "a row has no entity".to_owned())?;
        let period =
            when(&row["period"], "period")?.ok_or_else(|| "a row has no period".to_owned())?;
        if asked.0.is_some_and(|from| period < from) || asked.1.is_some_and(|to| period >= to) {
            return Err("a row's period is outside the period asked".into());
        }
        let period_end = when(&row["period_end"], "period_end")?;
        if period_end.is_some_and(|end| end < period) {
            return Err("a row's period_end is before its period".into());
        }
        let published_at = match &row["published_at"] {
            Value::Null => None,
            value => Some(
                value
                    .as_str()
                    .and_then(micros)
                    .ok_or_else(|| "published_at is not an instant (RFC 3339, UTC)".to_owned())?,
            ),
        };
        let stated = match &row["fields"] {
            Value::Object(stated) => stated,
            _ => return Err("a row has no fields".into()),
        };
        if let Some(unknown) = stated
            .keys()
            .find(|name| !fields.iter().any(|(declared, _)| declared == name))
        {
            return Err(format!(
                "a row states the field {unknown}, which is not declared"
            ));
        }
        let mut values = Vec::with_capacity(fields.len());
        for (name, kind) in fields {
            let value = match (stated.get(*name), kind) {
                (None | Some(Value::Null), _) => None,
                (Some(Value::String(text)), Kind::Decimal) => Some(
                    decimal(text)
                        .map(Scalar::Decimal)
                        .ok_or_else(|| format!("{name} is not a decimal string"))?,
                ),
                (Some(Value::String(text)), Kind::Integer) => Some(
                    integer(text)
                        .map(Scalar::Integer)
                        .ok_or_else(|| format!("{name} is not an integer string"))?,
                ),
                (Some(Value::String(text)), Kind::Text) => Some(Scalar::Text(text.clone())),
                (Some(Value::Bool(flag)), Kind::Flag) => Some(Scalar::Flag(*flag)),
                _ => return Err(format!("{name} is not of its declared type")),
            };
            values.push(value);
        }
        out.push(Observation {
            entity: entity.to_owned(),
            period,
            period_end,
            published_at,
            values,
        });
    }
    let next_cursor = match &answer["next_cursor"] {
        Value::Null => None,
        value => Some(
            value
                .as_str()
                .filter(|c| !c.is_empty() && c.len() <= CURSOR_BYTES)
                .ok_or_else(|| "next_cursor is not a string".to_owned())?
                .to_owned(),
        ),
    };
    let complete = match &answer["complete"] {
        Value::Null => next_cursor.is_none(),
        Value::Bool(complete) => *complete,
        _ => return Err("complete is not a boolean".into()),
    };
    if !complete && next_cursor.is_none() {
        return Err("the answer is not complete and has no next_cursor".into());
    }
    Ok(Page {
        rows: out,
        next_cursor,
        complete,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_datasets_are_read_as_declared_and_nothing_is_assumed() {
        let spec = json!({
            "terms": {"storable": "UNKNOWN"},
            "data": {"access": "GRANTED", "rate_limit": "2/s",
                "terms": {"storable": {"value": "CONDITIONAL", "conditions": ["own use"]}},
                "datasets": [
                    {"id": "retail.footfall.d1", "shape": "series", "schema_version": 2,
                     "title": "Footfall",
                     "entity": {"kind": "instrument", "class": "EQUITY", "scheme": "JP_CODE"},
                     "period": {"kind": "date", "zone": "Asia/Tokyo", "frequency": "P1D"},
                     "fields": [{"name": "visits", "type": "decimal", "unit": "count"},
                                {"name": "open", "type": "boolean"}, {"type": "decimal"}],
                     "publication": {"stamped": true, "availability": "instant"},
                     "storage": {"sealed": false}, "schedule": {"daily": true},
                     "history_from": "2019-01-01"},
                    {"id": "macro.level", "shape": "series", "access": "UNTESTED",
                     "terms": {"storable": "YES"},
                     "fields": [{"name": "level", "type": "x-ratio"}]},
                    {"id": "no.shape"}]}});
        let all = datasets(&spec);
        assert_eq!(
            all.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
            ["retail.footfall.d1", "macro.level"]
        );
        let first = &all[0];
        assert_eq!(first.schema_version, 2);
        assert_eq!(first.entity_kind.as_deref(), Some("instrument"));
        assert_eq!(first.entity_scheme.as_deref(), Some("JP_CODE"));
        assert_eq!(first.period_kind.as_deref(), Some("date"));
        assert_eq!(first.period_zone.as_deref(), Some("Asia/Tokyo"));
        // A field without a name or a type is not a field.
        assert_eq!(
            first
                .fields
                .iter()
                .map(|f| f.name.as_str())
                .collect::<Vec<_>>(),
            ["visits", "open"]
        );
        assert_eq!(first.fields[0].unit.as_deref(), Some("count"));
        assert!(first.stamped && first.daily);
        assert_eq!(first.availability, "instant");
        assert_eq!(first.access.as_deref(), Some("GRANTED"));
        assert_eq!(first.rate.map(Rate::interval_ms), Some(500));
        // Declared plain although storing is conditional: as declared.
        assert_eq!(
            first.storable,
            Storable::Conditional(vec!["own use".into()])
        );
        assert!(!first.sealed());
        // What is not declared: version 1, the next day, not stamped, not daily; sealed by
        // the terms; the dataset's own facts first.
        let second = &all[1];
        assert_eq!(
            (second.schema_version, second.availability.as_str()),
            (1, "next_day")
        );
        assert_eq!((second.stamped, second.daily), (false, false));
        assert_eq!(
            (second.entity_kind.as_deref(), second.period_kind.as_deref()),
            (None, None)
        );
        assert_eq!(second.access.as_deref(), Some("UNTESTED"));
        assert_eq!(second.storable, Storable::Yes);
        assert!(!second.sealed());
        assert_eq!(Kind::parse(&second.fields[0].kind), None);
        let conditional = datasets(&json!({"data": {"datasets": [
            {"id": "a", "shape": "series", "terms": {"storable": "CONDITIONAL"}}]}}));
        assert!(conditional[0].sealed());
        assert_eq!(
            datasets(&json!({"data": {"datasets": [{"id": "a", "shape": "series"}]}}))[0].storable,
            Storable::No("UNDECLARED".into())
        );
        assert!(datasets(&json!({})).is_empty());
    }

    const FIELDS: [(&str, Kind); 4] = [
        ("visits", Kind::Decimal),
        ("stores", Kind::Integer),
        ("note", Kind::Text),
        ("open", Kind::Flag),
    ];

    #[test]
    fn a_page_of_observations_is_read_whole_or_not_at_all() {
        let answer = json!({
            "rows": [
                {"entity": "7203", "period": "2026-12-10", "period_end": "2026-12-11",
                 "fields": {"visits": "-1234.5", "stores": "12", "note": "a", "open": true},
                 "published_at": "2026-12-11T06:00:00.250Z", "source_ref": "doc-1"},
                {"entity": "*", "period": "2026-12-10", "fields": {"visits": null}}],
            "next_cursor": "c2", "complete": false});
        let read = page(&answer, true, &FIELDS, (None, None)).unwrap();
        assert_eq!(
            (read.next_cursor.as_deref(), read.complete),
            (Some("c2"), false)
        );
        let first = &read.rows[0];
        assert_eq!(first.period, day("2026-12-10").unwrap());
        assert_eq!(first.period_end, day("2026-12-11"));
        assert_eq!(first.published_at, micros("2026-12-11T06:00:00.25Z"));
        assert_eq!(first.published_at.unwrap() % 1_000_000, 250_000);
        assert_eq!(
            first.values,
            [
                Some(Scalar::Decimal(-1234.5)),
                Some(Scalar::Integer(12)),
                Some(Scalar::Text("a".into())),
                Some(Scalar::Flag(true))
            ]
        );
        // What a row does not state stays unknown.
        assert_eq!(read.rows[1].values, [None, None, None, None]);
        assert_eq!(read.rows[1].published_at, None);
        // Without next_cursor and complete the answer is everything.
        let all = page(&json!({"rows": []}), true, &FIELDS, (None, None)).unwrap();
        assert_eq!(
            (all.rows.len(), all.next_cursor, all.complete),
            (0, None, true)
        );
        // An instant period.
        let timed = json!({"rows": [{"entity": "USD_JPY", "period": "2026-12-10T01:02:03Z",
            "fields": {}}]});
        let read = page(&timed, false, &FIELDS, (None, None)).unwrap();
        assert_eq!(read.rows[0].period, micros("2026-12-10T01:02:03Z").unwrap());

        let row = |change: &dyn Fn(&mut Value)| {
            let mut row = json!({"entity": "7203", "period": "2026-12-10", "fields": {}});
            change(&mut row);
            json!({"rows": [row]})
        };
        let from = day("2026-12-10");
        assert!(page(&row(&|_| {}), true, &FIELDS, (from, day("2026-12-11"))).is_ok());
        for (why, bad, asked) in [
            ("no rows", json!({}), (None, None)),
            ("no entity", row(&|r| r["entity"] = json!("")), (None, None)),
            (
                "no period",
                row(&|r| r["period"] = Value::Null),
                (None, None),
            ),
            (
                "instant for a day",
                row(&|r| r["period"] = json!("2026-12-10T00:00:00Z")),
                (None, None),
            ),
            ("before", row(&|_| {}), (day("2026-12-11"), None)),
            ("at to", row(&|_| {}), (None, from)),
            (
                "end before",
                row(&|r| r["period_end"] = json!("2026-12-09")),
                (None, None),
            ),
            (
                "published",
                row(&|r| r["published_at"] = json!("2026-12-11")),
                (None, None),
            ),
            (
                "no fields",
                row(&|r| r["fields"] = Value::Null),
                (None, None),
            ),
            (
                "undeclared",
                row(&|r| r["fields"] = json!({"other": "1"})),
                (None, None),
            ),
            (
                "number",
                row(&|r| r["fields"] = json!({"visits": 1})),
                (None, None),
            ),
            (
                "exponent",
                row(&|r| r["fields"] = json!({"visits": "1e3"})),
                (None, None),
            ),
            (
                "nan",
                row(&|r| r["fields"] = json!({"visits": "NaN"})),
                (None, None),
            ),
            (
                "fraction",
                row(&|r| r["fields"] = json!({"stores": "1.5"})),
                (None, None),
            ),
            (
                "flag",
                row(&|r| r["fields"] = json!({"open": "true"})),
                (None, None),
            ),
            (
                "text",
                row(&|r| r["fields"] = json!({"note": 1})),
                (None, None),
            ),
            (
                "cursor",
                json!({"rows": [], "next_cursor": 5}),
                (None, None),
            ),
            (
                "open end",
                json!({"rows": [], "complete": false}),
                (None, None),
            ),
        ] {
            assert!(page(&bad, true, &FIELDS, asked).is_err(), "{why}");
        }
    }
}
