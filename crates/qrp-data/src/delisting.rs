//! The `delisting_notices` rows a fetch of the JPX pages gives (docs/spec/data.md §4.11).

use std::collections::{HashMap, HashSet};

use crate::date::Date;
use crate::jpx::{Delisted, Designation, Supervision};
use crate::relation::{
    ANNOUNCED_DATE, ANNOUNCED_UNKNOWN, DelistingRow, EVENT_CONFIRMING, EVENT_RELEASED,
    EVENT_REVIEWING, InstrumentKey, SOURCE_DELISTED, SOURCE_DELISTED_ARCHIVE, SOURCE_SUPERVISION,
    STATUS_ACTIVE, SUPERVISION_SOURCE_ARCHIVE, SUPERVISION_SOURCE_PAGE, SupervisionRow,
};

/// What a fetch of the JPX pages is read with.
pub(crate) struct Fetch<'a> {
    /// The day of the fetch (a past delisting is usable from its own day; one still to come
    /// from the session after the day it is first seen).
    pub fetched: Date,
    /// 上場廃止銘柄一覧; `archive`: a yearly page of past delistings.
    pub list: Option<&'a [Delisted]>,
    pub archive: bool,
    /// Rows of 上場廃止銘柄一覧 that only give a decision its delisting day and reason; they
    /// state no row of their own.
    pub lookup: &'a [Delisted],
    /// 指定履歴.
    pub history: Option<&'a [Supervision]>,
}

/// The rows (in a fixed order) and the number of page rows of an instrument the Data Plane
/// does not know. `known`: the (instrument, delisting day) pairs the Data Plane already has a
/// row for, which a list row does not state again (so that a delisting still to come is
/// first seen once, however often the page is fetched).
pub(crate) fn rows(
    fetch: &Fetch<'_>,
    next_session: &dyn Fn(Date) -> Date,
    instrument: &dyn Fn(&str) -> Option<u32>,
    known: &HashSet<(u32, i32)>,
) -> (Vec<(InstrumentKey, DelistingRow)>, usize) {
    let mut out = Vec::new();
    let mut ignored = 0;
    let mut covered: HashSet<(u32, i32)> = known.clone();
    let mut by_code: HashMap<&str, Vec<&Delisted>> = HashMap::new();
    for row in fetch.list.unwrap_or_default().iter().chain(fetch.lookup) {
        by_code.entry(row.code.as_str()).or_default().push(row);
    }
    for rows in by_code.values_mut() {
        rows.sort_by_key(|r| r.date);
    }
    for row in fetch.history.unwrap_or_default() {
        if row.designation != Designation::DelistingDecided {
            continue;
        }
        let Some(i) = instrument(&row.code) else {
            ignored += 1;
            continue;
        };
        let listed = by_code
            .get(row.code.as_str())
            .and_then(|rows| rows.iter().find(|d| d.date >= row.date));
        if let Some(listed) = listed {
            covered.insert((i, listed.date.0));
        }
        out.push((
            (i, next_session(row.date).0),
            DelistingRow {
                delisting_date: listed.map(|d| d.date.0),
                announced_on: Some(row.date.0),
                announced_precision: ANNOUNCED_DATE,
                source: SOURCE_SUPERVISION,
                status: STATUS_ACTIVE,
                reason: listed.map(|d| d.reason.clone()),
            },
        ));
    }
    for row in fetch.list.unwrap_or_default() {
        let Some(i) = instrument(&row.code) else {
            ignored += 1;
            continue;
        };
        if !covered.insert((i, row.date.0)) {
            continue;
        }
        let (usable, source) = if row.date <= fetch.fetched {
            (
                row.date,
                if fetch.archive {
                    SOURCE_DELISTED_ARCHIVE
                } else {
                    SOURCE_DELISTED
                },
            )
        } else {
            (next_session(fetch.fetched), SOURCE_DELISTED)
        };
        out.push((
            (i, usable.0),
            DelistingRow {
                delisting_date: Some(row.date.0),
                announced_on: None,
                announced_precision: ANNOUNCED_UNKNOWN,
                source,
                status: STATUS_ACTIVE,
                reason: Some(row.reason.clone()),
            },
        ));
    }
    (out, ignored)
}

/// The `supervision_events` rows of 指定履歴 `history` (docs/spec/data.md §4.11): a row of
/// 監理銘柄（確認中・審査中）is an event usable from the session after its designation day, and
/// its release day (解除年月日), when it has one, is a `RELEASED` event usable from the session
/// after it. `known`: the keys the Data Plane already has, which are not stated again. The
/// rows of 上場廃止の決定・整理銘柄指定 are the notices' (not events). Where a designation and
/// a release are usable from the same session of an instrument (a 確認中 released as it
/// becomes 審査中), the designation is the event: the instrument stays supervised.
pub(crate) fn supervision_rows(
    history: &[Supervision],
    archive: bool,
    next_session: &dyn Fn(Date) -> Date,
    instrument: &dyn Fn(&str) -> Option<u32>,
    known: &HashSet<InstrumentKey>,
) -> Vec<(InstrumentKey, SupervisionRow)> {
    let source = if archive {
        SUPERVISION_SOURCE_ARCHIVE
    } else {
        SUPERVISION_SOURCE_PAGE
    };
    let mut designated: Vec<(InstrumentKey, SupervisionRow)> = Vec::new();
    let mut released: Vec<(InstrumentKey, SupervisionRow)> = Vec::new();
    for row in history {
        let event = match row.designation {
            Designation::SupervisionConfirming => EVENT_CONFIRMING,
            Designation::SupervisionReviewing => EVENT_REVIEWING,
            Designation::DelistingDecided => continue,
        };
        let Some(i) = instrument(&row.code) else {
            continue;
        };
        designated.push((
            (i, next_session(row.date).0),
            SupervisionRow {
                event_date: row.date.0,
                event,
                source,
                status: STATUS_ACTIVE,
            },
        ));
        if let Some(day) = row.released {
            released.push((
                (i, next_session(day).0),
                SupervisionRow {
                    event_date: day.0,
                    event: EVENT_RELEASED,
                    source,
                    status: STATUS_ACTIVE,
                },
            ));
        }
    }
    let mut seen: HashSet<InstrumentKey> = known.clone();
    let mut out = Vec::new();
    // Designations first: a release usable on the same session as a designation is dropped.
    for (key, row) in designated.into_iter().chain(released) {
        if seen.insert(key) {
            out.push((key, row));
        }
    }
    out
}
