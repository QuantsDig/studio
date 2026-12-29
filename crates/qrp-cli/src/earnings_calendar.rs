//! The earnings announcements the companies have scheduled, as the Data Plane knows them on its
//! last day: `POST /api/earnings-calendar` (docs/spec/data.md §4.12). Read-only facts for the
//! operations report; it saves nothing and carries no verdict, label or threshold.
//!
//! The schedule is the one the latest `fins` row in effect on the Data Plane's last day `D`
//! holds (the dates the company had announced by `D`, J-Quants `fins/earnings-date`), so a date
//! announced after `D` is not in it, whatever the clock says.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use qrp_data::{
    ClassificationColumns, Date, FINS_QUARTERS, FINS_SCHEDULE, FinsColumns, View, jp_sessions_until,
};
use serde_json::{Value, json};

use crate::clock;
use crate::features;
use crate::http::Response;
use crate::strategies::bad;

type Answer = Result<Response, Response>;

/// The quarters of a `fins` row's schedule, in the order of its columns.
const QUARTERS: [&str; FINS_QUARTERS] = ["1q", "2q", "3q", "fy"];
/// The days after `D` the answer reaches when `to` is not asked.
const DEFAULT_DAYS: i32 = 31;
/// The longest span `from..=to` accepted (calendar days).
const MAX_DAYS: i32 = 366;

/// One scheduled announcement.
struct Event {
    instrument_id: String,
    quarter: &'static str,
    date: Date,
}

/// `POST /api/earnings-calendar` `{from?, to?, instruments?}` →
/// `{today, data_last_day, days_before_today, from, to, events: [{instrument_id, code, name,
/// quarter, date, sessions_until, listed_on_last_day}], unknown_instruments}`.
/// `from`/`to` (YYYY-MM-DD) default to `D` and `D` + 31 days; `instruments` are instrument ids
/// (`JP_7203`) or securities codes (`7203`, `72030`; omitted: every instrument).
pub(crate) fn earnings_calendar(data_root: &Path, body: &Value) -> Answer {
    let view = features::open_view(data_root)?;
    let (today, _) = clock::jst_day_hour(clock::now_secs());
    let Some(last) = view.daily_market_coverage().map(|c| c.last) else {
        // No prices: no day to read the schedule at.
        return Ok(Response::json(
            200,
            &json!({
                "today": today.to_string(), "data_last_day": null, "days_before_today": null,
                "from": null, "to": null, "events": [], "unknown_instruments": [],
            }),
        ));
    };
    let day = |key: &str, default: Date| -> Result<Date, Response> {
        match &body[key] {
            Value::Null => Ok(default),
            Value::String(text) => Date::parse(text).ok_or_else(|| {
                bad(
                    "INVALID_EARNINGS_CALENDAR",
                    &format!("{key} は日付（YYYY-MM-DD）です"),
                )
            }),
            _ => Err(bad(
                "INVALID_EARNINGS_CALENDAR",
                &format!("{key} は日付（YYYY-MM-DD）です"),
            )),
        }
    };
    let from = day("from", last)?;
    let to = day("to", Date(last.0 + DEFAULT_DAYS))?;
    if to < from {
        return Err(bad(
            "INVALID_EARNINGS_CALENDAR",
            "from は to より前の日です",
        ));
    }
    if to.0 - from.0 >= MAX_DAYS {
        return Err(bad(
            "INVALID_EARNINGS_CALENDAR",
            &format!("from と to は{MAX_DAYS}日の範囲までです"),
        ));
    }
    let (ids, unknown) = chosen(&view, &body["instruments"])?;
    let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let mut events = scheduled(&view, &id_refs, last, from, to);
    // The instruments that have an event: their names and whether they were priced on `D`.
    let with_events: BTreeSet<String> = events.iter().map(|e| e.instrument_id.clone()).collect();
    let with_events: Vec<&str> = with_events.iter().map(String::as_str).collect();
    let names = names(&view, &with_events, last);
    let priced: BTreeSet<String> = priced_on(&view, &with_events, last)
        .into_iter()
        .map(str::to_owned)
        .collect();
    events.sort_by(|a, b| {
        let code = |e: &Event| names.get(&e.instrument_id).map(|n| n.0.clone());
        (a.date, code(a), &a.instrument_id, a.quarter).cmp(&(
            b.date,
            code(b),
            &b.instrument_id,
            b.quarter,
        ))
    });
    let list: Vec<Value> = events
        .iter()
        .map(|event| {
            let (code, name) = names.get(&event.instrument_id).cloned().unwrap_or_default();
            json!({
                "instrument_id": event.instrument_id,
                "code": non_empty(code),
                "name": non_empty(name),
                "quarter": event.quarter,
                "date": event.date.to_string(),
                "sessions_until": jp_sessions_until(last, event.date),
                "listed_on_last_day": priced.contains(event.instrument_id.as_str()),
            })
        })
        .collect();
    Ok(Response::json(
        200,
        &json!({
            "today": today.to_string(),
            "data_last_day": last.to_string(),
            "days_before_today": today.0 - last.0,
            "from": from.to_string(),
            "to": to.to_string(),
            "events": list,
            "unknown_instruments": unknown,
        }),
    ))
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

/// The instrument ids asked (`instruments`: ids or codes; null: all) and the entries that name
/// none the Lake knows.
fn chosen(view: &View, asked: &Value) -> Result<(Vec<String>, Vec<String>), Response> {
    let mut known: Vec<String> = view
        .instrument_ids()
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect();
    known.sort_unstable();
    let items = match asked {
        Value::Null => return Ok((known, Vec::new())),
        Value::Array(items) => items,
        _ => {
            return Err(bad(
                "INVALID_EARNINGS_CALENDAR",
                "instruments は銘柄IDか証券コードの配列です",
            ));
        }
    };
    let mut ids = BTreeSet::new();
    let mut unknown = Vec::new();
    for item in items {
        let text = item.as_str().map(str::trim).ok_or_else(|| {
            bad(
                "INVALID_EARNINGS_CALENDAR",
                "instruments は銘柄IDか証券コードの配列です",
            )
        })?;
        // An id is `JP_` and the 4 digits (`JP_7203`); the 5-digit securities code ends in 0.
        let digits = text.trim_start_matches("JP_");
        let digits = if digits.len() == 5 && digits.ends_with('0') {
            &digits[..4]
        } else {
            digits
        };
        let found = known
            .iter()
            .find(|id| id.trim_start_matches("JP_") == digits);
        match found {
            Some(id) => {
                ids.insert(id.clone());
            }
            None => unknown.push(text.to_owned()),
        }
    }
    Ok((ids.into_iter().collect(), unknown))
}

/// The announcements with a date in `from..=to` of the latest `fins` row of each instrument on
/// or before `last`.
fn scheduled(view: &View, ids: &[&str], last: Date, from: Date, to: Date) -> Vec<Event> {
    let fins = view.fins(ids, Date(i32::MIN), last);
    let mut out = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        // The row in effect on `last` is the last one of the range (which ends there).
        let mut latest: Option<[Option<f64>; FINS_QUARTERS]> = None;
        for chunk in fins.chunks_from(i, last) {
            let columns = FinsColumns::new(&chunk);
            for row in 0..chunk.len() {
                if columns.session_dates[row] <= last.0 {
                    latest = Some(std::array::from_fn(|q| {
                        columns.numbers[FINS_SCHEDULE + q].get(row)
                    }));
                }
            }
        }
        let Some(dates) = latest else {
            continue;
        };
        for (quarter, date) in QUARTERS.iter().zip(dates) {
            let Some(date) = date.map(|d| Date(d as i32)) else {
                continue;
            };
            if from <= date && date <= to {
                out.push(Event {
                    instrument_id: (*id).to_owned(),
                    quarter,
                    date,
                });
            }
        }
    }
    out
}

/// The latest `(code, name)` of each instrument on or before `until`.
fn names(view: &View, ids: &[&str], until: Date) -> BTreeMap<String, (String, String)> {
    let classification = view.classification(ids, Date(i32::MIN), until);
    let mut out = BTreeMap::new();
    for (i, id) in ids.iter().enumerate() {
        let mut latest: Option<(i32, String, String)> = None;
        for chunk in classification.chunks_from(i, until) {
            let columns = ClassificationColumns::new(&chunk);
            for (row, from) in columns.effective_from.iter().enumerate() {
                if *from <= until.0 && latest.as_ref().is_none_or(|(d, _, _)| *from >= *d) {
                    latest = Some((
                        *from,
                        columns.code.get(row).unwrap_or_default().to_owned(),
                        columns.name.get(row).unwrap_or_default().to_owned(),
                    ));
                }
            }
        }
        if let Some((_, code, name)) = latest {
            out.insert((*id).to_owned(), (code, name));
        }
    }
    out
}

/// The instruments among `ids` that have a daily bar on `day`.
fn priced_on<'a>(view: &View, ids: &[&'a str], day: Date) -> BTreeSet<&'a str> {
    let bars = view.daily_market(ids, day, day);
    let mut out = BTreeSet::new();
    if let Some(rows) = bars.on_day(day) {
        for (i, id) in ids.iter().enumerate() {
            if rows.row(i).is_some() {
                out.insert(*id);
            }
        }
    }
    out
}
