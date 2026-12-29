//! The declared relations of the Data Plane as QQL reads them (docs/spec/qql.md §2.13):
//! `series_catalog` lists what each relation holds, `series_rows` reads the rows of one
//! entity of one relation, as stored or as they were readable at an instant.

use std::collections::BTreeMap;

use qrp_data::{Date, Declared, DeclaredChunk, FieldKind, FieldValue, PeriodKind, View};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::QqlError;
use crate::fx::{invalid, limit_order, only_keys};

const DAY_MICROS: i64 = 86_400_000_000;

/// Whether `query` is one of this module's kinds.
pub fn is_series(query: &Value) -> bool {
    matches!(
        query["kind"].as_str(),
        Some("series_catalog" | "series_rows")
    )
}

/// A compiled `series_catalog` or `series_rows`.
pub struct SeriesQuery {
    pub id: String,
    pub canonical: Value,
    rows: Option<Rows>,
}

struct Rows {
    relation: String,
    entity: String,
    /// The first and the last day (UTC) of the periods read.
    from: Option<Date>,
    to: Option<Date>,
    /// UTC microseconds: only the rows readable by then, the last one of each period.
    as_of: Option<i64>,
    limit: usize,
    newest_first: bool,
}

fn text<'a>(object: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, QqlError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if !text.is_empty() => Ok(Some(text)),
        _ => Err(invalid(format!("{key} は文字で書きます"))),
    }
}

fn day(object: &Map<String, Value>, key: &str) -> Result<Option<Date>, QqlError> {
    text(object, key)?
        .map(|text| {
            Date::parse(text).ok_or_else(|| invalid(format!("{key} は YYYY-MM-DD の日付です")))
        })
        .transpose()
}

/// `YYYY-MM-DD` (the end of that UTC day) or `YYYY-MM-DDTHH:MM:SSZ`, as UTC microseconds.
fn instant(text: &str) -> Option<i64> {
    if let Some(day) = Date::parse(text) {
        return Some((i64::from(day.0) + 1) * DAY_MICROS - 1);
    }
    let (day, time) = text.strip_suffix('Z')?.split_once('T')?;
    let day = Date::parse(day)?;
    let mut parts = time.split(':');
    let (hour, minute, second) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || [hour, minute, second].iter().any(|part| part.len() != 2) {
        return None;
    }
    let (hour, minute, second): (i64, i64, i64) = (
        hour.parse().ok()?,
        minute.parse().ok()?,
        second.parse().ok()?,
    );
    (hour < 24 && minute < 60 && second < 60)
        .then(|| i64::from(day.0) * DAY_MICROS + (hour * 3_600 + minute * 60 + second) * 1_000_000)
}

/// UTC microseconds as `YYYY-MM-DDTHH:MM:SSZ` (with the microseconds when there are any).
fn instant_text(micros: i64) -> String {
    let day = Date(micros.div_euclid(DAY_MICROS) as i32);
    let rest = micros.rem_euclid(DAY_MICROS);
    let (seconds, fraction) = (rest / 1_000_000, rest % 1_000_000);
    let clock = format!(
        "{:02}:{:02}:{:02}",
        seconds / 3_600,
        seconds / 60 % 60,
        seconds % 60
    );
    if fraction == 0 {
        format!("{day}T{clock}Z")
    } else {
        format!("{day}T{clock}.{fraction:06}Z")
    }
}

pub fn compile(query: &Value) -> Result<SeriesQuery, QqlError> {
    let object = query
        .as_object()
        .ok_or_else(|| invalid("問い合わせは JSON のオブジェクトです"))?;
    let (canonical, rows) = match object.get("kind").and_then(Value::as_str) {
        Some("series_catalog") => {
            only_keys(object, &["kind"], "series_catalog")?;
            (json!({"kind": "series_catalog"}), None)
        }
        Some("series_rows") => {
            only_keys(
                object,
                &[
                    "kind", "relation", "entity", "from", "to", "as_of", "limit", "order",
                ],
                "series_rows",
            )?;
            let relation = text(object, "relation")?
                .ok_or_else(|| invalid("relation（series_catalog が言う名前）が要ります"))?;
            let entity =
                text(object, "entity")?.ok_or_else(|| invalid("entity（鍵）が要ります"))?;
            let (from, to) = (day(object, "from")?, day(object, "to")?);
            if matches!((from, to), (Some(from), Some(to)) if from > to) {
                return Err(invalid("from は to 以前の日付です"));
            }
            let as_of = text(object, "as_of")?
                .map(|text| {
                    instant(text).ok_or_else(|| {
                        invalid("as_of は YYYY-MM-DD（その日の終わり、UTC）か YYYY-MM-DDTHH:MM:SSZ です")
                    })
                })
                .transpose()?;
            let (limit, newest_first) = limit_order(object)?;
            let canonical = json!({
                "kind": "series_rows",
                "relation": relation,
                "entity": entity,
                "from": from.map(|day| day.to_string()),
                "to": to.map(|day| day.to_string()),
                "as_of": as_of.map(instant_text),
                "limit": limit,
                "order": if newest_first { "desc" } else { "asc" },
            });
            let rows = Rows {
                relation: relation.to_owned(),
                entity: entity.to_owned(),
                from,
                to,
                as_of,
                limit,
                newest_first,
            };
            (canonical, Some(rows))
        }
        _ => return Err(invalid("kind は series_catalog か series_rows です")),
    };
    Ok(SeriesQuery {
        id: crate::query::hex(&Sha256::digest(canonical.to_string().as_bytes())),
        canonical,
        rows,
    })
}

fn kind_name(kind: FieldKind) -> &'static str {
    match kind {
        FieldKind::Decimal => "decimal",
        FieldKind::Integer => "integer",
        FieldKind::Text => "string",
        FieldKind::Flag => "boolean",
    }
}

fn described(declared: Declared<'_>) -> Value {
    let declaration = declared.declaration();
    let availability = serde_json::to_value(declaration.availability).unwrap_or(Value::Null);
    json!({
        "relation": declaration.relation(),
        "provider": declaration.provider,
        "dataset": declaration.dataset,
        "schema_version": declaration.schema_version,
        "entity": declaration.entity,
        "period": match declaration.period {
            PeriodKind::Date => "date",
            PeriodKind::Time => "time",
        },
        "availability": availability,
        "sealed": declaration.sealed,
        "fields": declaration.fields.iter().map(|field| json!({
            "name": field.name,
            "type": kind_name(field.kind),
            "unit": field.unit,
        })).collect::<Vec<_>>(),
        "rows": declared.rows(),
        "usable_span": declared.span().map(|(first, last)| json!([first.to_string(), last.to_string()])),
    })
}

/// The UTC day a row's period starts on.
fn period_day(kind: PeriodKind, period: i64) -> i64 {
    match kind {
        PeriodKind::Date => period,
        PeriodKind::Time => period.div_euclid(DAY_MICROS),
    }
}

fn period_text(kind: PeriodKind, period: i64) -> String {
    match kind {
        PeriodKind::Date => Date(period as i32).to_string(),
        PeriodKind::Time => instant_text(period),
    }
}

fn row(declared: Declared<'_>, chunk: &DeclaredChunk<'_>, i: usize) -> Value {
    let declaration = declared.declaration();
    let values: Map<String, Value> = declaration
        .fields
        .iter()
        .enumerate()
        .map(|(field, declared)| {
            let value = match chunk.value(field, i) {
                None => Value::Null,
                Some(FieldValue::Decimal(value)) => json!(value),
                Some(FieldValue::Integer(value)) => json!(value),
                Some(FieldValue::Text(value)) => json!(value),
                Some(FieldValue::Flag(value)) => json!(value),
            };
            (declared.name.clone(), value)
        })
        .collect();
    json!({
        "period": period_text(declaration.period, chunk.period(i)),
        "period_end": chunk.period_end(i).map(|end| period_text(declaration.period, end)),
        "usable_from": chunk.usable_from(i).map(instant_text),
        "published_at": chunk.published_at(i).map(instant_text),
        "fetched_at": instant_text(chunk.fetched_at(i)),
        "batch": chunk.batch(i),
        "values": values,
    })
}

pub fn run(view: &View, query: &SeriesQuery) -> Result<Value, QqlError> {
    let Some(asked) = &query.rows else {
        return Ok(json!({
            "kind": "series_catalog",
            "relations": view.declared_relations().map(described).collect::<Vec<_>>(),
        }));
    };
    let declared = view.declared(&asked.relation).ok_or_else(|| {
        QqlError::new(
            "QQL_SERIES_NOT_FOUND",
            format!(
                "relation {} はありません（series_catalog で名前を確かめます）",
                asked.relation
            ),
        )
    })?;
    let kind = declared.declaration().period;
    let chunks = declared.entity(&asked.entity);
    let in_days = |period: i64| {
        let day = period_day(kind, period);
        asked.from.is_none_or(|from| day >= i64::from(from.0))
            && asked.to.is_none_or(|to| day <= i64::from(to.0))
    };
    // The rows in the order they became readable (held rows by when they were received).
    let mut picked: Vec<(usize, usize)> = Vec::new();
    for (c, chunk) in chunks.iter().enumerate() {
        for i in 0..chunk.len() {
            if !in_days(chunk.period(i)) {
                continue;
            }
            match asked.as_of {
                None => picked.push((c, i)),
                Some(as_of) if chunk.usable_from(i).is_some_and(|from| from <= as_of) => {
                    picked.push((c, i));
                }
                Some(_) => {}
            }
        }
    }
    if asked.as_of.is_some() {
        // Of each period, the row that became readable last; by period.
        let mut latest: BTreeMap<i64, (i64, usize, usize)> = BTreeMap::new();
        for (c, i) in picked {
            let usable = chunks[c].usable_from(i).unwrap_or(i64::MIN);
            let entry = latest.entry(chunks[c].period(i)).or_insert((usable, c, i));
            if usable >= entry.0 {
                *entry = (usable, c, i);
            }
        }
        picked = latest.into_values().map(|(_, c, i)| (c, i)).collect();
    }
    let total = picked.len();
    if asked.newest_first {
        picked.reverse();
    }
    picked.truncate(asked.limit);
    Ok(json!({
        "kind": "series_rows",
        "relation": asked.relation,
        "entity": asked.entity,
        "availability": serde_json::to_value(declared.declaration().availability).unwrap_or(Value::Null),
        "as_of": asked.as_of.map(instant_text),
        "total": total,
        "truncated": total > picked.len(),
        "rows": picked
            .into_iter()
            .map(|(c, i)| row(declared, &chunks[c], i))
            .collect::<Vec<_>>(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_are_read_and_written_in_utc() {
        assert_eq!(
            instant("1970-01-02T00:00:01Z"),
            Some(DAY_MICROS + 1_000_000)
        );
        assert_eq!(instant("1970-01-01"), Some(DAY_MICROS - 1));
        for wrong in [
            "1970-01-01T00:00:00",
            "1970-01-01T24:00:00Z",
            "1970-01-01T0:0:0Z",
            "x",
        ] {
            assert_eq!(instant(wrong), None, "{wrong}");
        }
        assert_eq!(instant_text(DAY_MICROS + 1_000_000), "1970-01-02T00:00:01Z");
        assert_eq!(instant_text(1), "1970-01-01T00:00:00.000001Z");
    }

    #[test]
    fn a_query_is_refused_for_what_it_does_not_say() {
        let code = |query: Value| compile(&query).err().map(|error| error.code);
        assert!(compile(&json!({"kind": "series_catalog"})).is_ok());
        assert_eq!(
            code(json!({"kind": "series_catalog", "relation": "a.b.v1"})),
            Some("QQL_INVALID_QUERY")
        );
        assert_eq!(
            code(json!({"kind": "series_rows"})),
            Some("QQL_INVALID_QUERY")
        );
        assert_eq!(
            code(json!({"kind": "series_rows", "relation": "a.b.v1"})),
            Some("QQL_INVALID_QUERY")
        );
        let base = json!({"kind": "series_rows", "relation": "a.b.v1", "entity": "X"});
        assert!(compile(&base).is_ok());
        for (key, value) in [
            ("from", json!("2024-13-01")),
            ("as_of", json!("soon")),
            ("limit", json!(0)),
            ("order", json!("up")),
        ] {
            let mut query = base.clone();
            query[key] = value;
            assert_eq!(code(query), Some("QQL_INVALID_QUERY"), "{key}");
        }
        let mut backwards = base.clone();
        backwards["from"] = json!("2024-02-01");
        backwards["to"] = json!("2024-01-01");
        assert_eq!(code(backwards), Some("QQL_INVALID_QUERY"));
        // The same question has the same id whatever the order of its keys and defaults.
        let said = compile(
            &json!({"entity": "X", "kind": "series_rows", "relation": "a.b.v1",
            "limit": crate::fx::DEFAULT_LIMIT, "order": "asc"}),
        )
        .unwrap();
        assert_eq!(said.id, compile(&base).unwrap().id);
    }
}
