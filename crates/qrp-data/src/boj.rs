//! Validation of an already-received 日本銀行 時系列統計データ `getDataCode` response body for
//! the USD/JPY spot rate at 17:00 in Tokyo (`FM08` `FXERD04`). What the rows are staged with is
//! [`crate::Ingest::stage_usdjpy`], the same for every source.

use std::collections::HashSet;

use serde_json::Value;

use crate::date::Date;
use crate::error::Rejection;

/// The series code of the USD/JPY spot rate at 17:00 (東京市場 ドル・円 スポット 17時時点).
pub const USDJPY_SERIES: &str = "FXERD04";

/// Returns `(date, JPY per USD)` of the days in `from..=to`, ascending; a day the source
/// answers `null` (a holiday) is `None`. The `null`s after the last value are left out: those
/// days may not be published yet, and a later fetch reads them again.
pub fn usdjpy(body: &[u8], from: Date, to: Date) -> Result<Vec<(Date, Option<f64>)>, Rejection> {
    let invalid = || Rejection::BojInvalidResponse;
    let response: Value = serde_json::from_slice(body).map_err(|_| invalid())?;
    if response
        .get("STATUS")
        .is_some_and(|status| status.as_u64() != Some(200) && status.as_str() != Some("200"))
    {
        return Err(invalid());
    }
    // One series per request: a response continued on another page is not expected.
    if response
        .get("NEXTPOSITION")
        .is_some_and(|next| !next.is_null())
    {
        return Err(invalid());
    }
    let series = response["RESULTSET"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .find(|s| s["SERIES_CODE"].as_str() == Some(USDJPY_SERIES))
        .ok_or_else(invalid)?;
    let dates = series["VALUES"]["SURVEY_DATES"]
        .as_array()
        .ok_or_else(invalid)?;
    let values = series["VALUES"]["VALUES"].as_array().ok_or_else(invalid)?;
    if dates.len() != values.len() {
        return Err(invalid());
    }
    let mut seen = HashSet::with_capacity(dates.len());
    let mut rows = Vec::with_capacity(dates.len());
    for (date, value) in dates.iter().zip(values) {
        let date = survey_date(date).ok_or_else(invalid)?;
        let value = match value {
            Value::Null => None,
            Value::Number(n) => Some(n.as_f64().ok_or_else(invalid)?),
            Value::String(text) => Some(text.trim().parse::<f64>().map_err(|_| invalid())?),
            _ => return Err(invalid()),
        };
        if value.is_some_and(|x| !(x.is_finite() && x > 0.0)) || !seen.insert(date) {
            return Err(invalid());
        }
        if (from..=to).contains(&date) {
            rows.push((date, value));
        }
    }
    rows.sort_by_key(|(date, _)| *date);
    let published = rows
        .iter()
        .rposition(|(_, v)| v.is_some())
        .map_or(0, |i| i + 1);
    rows.truncate(published);
    Ok(rows)
}

/// A daily survey date: `YYYYMMDD` as a number or a string (or `YYYY-MM-DD`).
fn survey_date(value: &Value) -> Option<Date> {
    let text = match value {
        Value::Number(n) => n.as_u64()?.to_string(),
        Value::String(s) => s.replace('-', ""),
        _ => return None,
    };
    if text.len() != 8 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Date::parse(&format!("{}-{}-{}", &text[..4], &text[4..6], &text[6..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Date {
        Date::parse(text).unwrap()
    }

    fn body(dates: &str, values: &str) -> String {
        format!(
            r#"{{"STATUS":200,"MESSAGEID":"M181000I","MESSAGE":"正常に終了しました。","NEXTPOSITION":null,"RESULTSET":[{{"SERIES_CODE":"FXERD04","FREQUENCY":"DAILY","LAST_UPDATE":20261023,"VALUES":{{"SURVEY_DATES":[{dates}],"VALUES":[{values}]}}}}]}}"#
        )
    }

    #[test]
    fn holidays_are_null_and_unpublished_days_are_left_out() {
        let text = body(
            "20261016,20261017,20261019,20261020,20261021,20261022,20261023",
            "150.1,null,150.3,null,150.5,null,null",
        );
        assert_eq!(
            usdjpy(text.as_bytes(), day("2026-10-17"), day("2026-10-31")).unwrap(),
            vec![
                (day("2026-10-17"), None),
                (day("2026-10-19"), Some(150.3)),
                (day("2026-10-20"), None),
                (day("2026-10-21"), Some(150.5)),
            ]
        );
    }

    #[test]
    fn dates_as_strings_are_read() {
        let text = body(r#""20261021","2026-10-22""#, r#"150.5,"150.6""#);
        assert_eq!(
            usdjpy(text.as_bytes(), day("2026-10-01"), day("2026-10-31")).unwrap(),
            vec![
                (day("2026-10-21"), Some(150.5)),
                (day("2026-10-22"), Some(150.6))
            ]
        );
    }

    #[test]
    fn invalid_responses_are_rejected() {
        let (from, to) = (day("2026-01-01"), day("2026-12-31"));
        for text in [
            body("20261021", "0"),
            body("20261021", "-1"),
            body("20261021", "true"),
            body("20261021", r#""abc""#),
            body("2026102", "150"),
            body("20261321", "150"),
            body("20261021,20261021", "150,150"),
            body("20261021,20261022", "150"),
            body("20261021", "150").replace(r#""STATUS":200"#, r#""STATUS":400"#),
            body("20261021", "150").replace(r#""NEXTPOSITION":null"#, r#""NEXTPOSITION":2"#),
            body("20261021", "150").replace("FXERD04", "FXERD01"),
            r#"{"RESULTSET":null}"#.to_owned(),
            "not json".to_owned(),
        ] {
            assert_eq!(
                usdjpy(text.as_bytes(), from, to),
                Err(Rejection::BojInvalidResponse),
                "{text}"
            );
        }
    }
}
