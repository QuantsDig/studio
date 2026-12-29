//! The delisting notices as a trading rule reads them (docs/spec/data.md §4.11,
//! strategy.md §4.3): per instrument, from which decision day a notice is usable, and what
//! it says about the delisting.

use std::collections::HashMap;

use crate::date::Date;
use crate::relation::{
    ANNOUNCED_UNKNOWN, DelistingColumns, EVENT_RELEASED, STATUS_ACTIVE, SupervisionColumns,
};
use crate::store::View;

/// One `delisting_notices` row of an instrument.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GateNotice {
    /// The first decision day that may use the row (the table's key).
    pub usable_from: i32,
    /// The row states the delisting (`status` 有効); a withdrawn row ends it.
    pub active: bool,
    /// The delisting day, when the row has it.
    pub delisting_date: Option<i32>,
    /// The day the delisting was decided; `None` when the source does not say.
    pub announced_on: Option<i32>,
}

/// What the notices say about each instrument of a request, in the request's order. Built
/// once per run: most instruments have no row, and the rule costs one check for them.
#[derive(Clone, Default, Debug)]
pub struct DelistingGate {
    /// Per instrument, its rows by `usable_from` (empty without a notice).
    notices: Vec<Vec<GateNotice>>,
    any: bool,
    /// The same instruments' supervision (監理銘柄). A purchase is banned while an instrument is
    /// supervised ([`DelistingGate::supervised`]); a holding is not sold for it.
    supervision: SupervisionGate,
}

impl DelistingGate {
    /// The notices of `ids` (all dates; a notice is read as of the decision day by
    /// [`DelistingGate::usable`]). A Data Plane without the relation gives an empty gate.
    pub fn new(view: &View, ids: &[&str]) -> DelistingGate {
        // The rows of the whole view are read once; a request takes its instruments' from them.
        let cache = view.delisting_cache.get_or_init(|| {
            let all: Vec<&str> = view.instrument_ids().collect();
            let selection = view.delisting_notices(&all, Date(i32::MIN), Date(i32::MAX));
            let mut by_id = HashMap::new();
            for (i, id) in all.iter().enumerate() {
                let mut own = Vec::new();
                for chunk in selection.chunks(i) {
                    let columns = DelistingColumns::new(&chunk);
                    for (row, &usable_from) in columns.usable_from.iter().enumerate() {
                        own.push(GateNotice {
                            usable_from,
                            active: columns.status[row] == STATUS_ACTIVE,
                            delisting_date: columns.delisting_date(row),
                            announced_on: columns
                                .announced_on(row)
                                .filter(|_| columns.announced_precision[row] != ANNOUNCED_UNKNOWN),
                        });
                    }
                }
                if !own.is_empty() {
                    own.sort_by_key(|n| n.usable_from);
                    by_id.insert((*id).to_owned(), own);
                }
            }
            by_id
        });
        let mut any = false;
        let notices = ids
            .iter()
            .map(|id| {
                let own = cache.get(*id).cloned().unwrap_or_default();
                any |= !own.is_empty();
                own
            })
            .collect();
        DelistingGate {
            notices,
            any,
            supervision: SupervisionGate::new(view, ids),
        }
    }

    /// A gate that finds no notice (for a run that does not apply the rule).
    pub fn none() -> DelistingGate {
        DelistingGate::default()
    }

    /// Whether any instrument has a notice.
    pub fn any(&self) -> bool {
        self.any
    }

    /// Whether instrument `lane` has a supervision event (on some day).
    pub fn has_supervision(&self, lane: usize) -> bool {
        !self.supervision.events(lane).is_empty()
    }

    /// Whether instrument `lane` is supervised in the decision of `day` (Date32), see
    /// [`SupervisionGate::supervised`].
    #[inline]
    pub fn supervised(&self, lane: usize, day: i32) -> bool {
        self.supervision.supervised(lane, day)
    }

    /// Whether instrument `lane` has a notice (usable on some day).
    pub fn has(&self, lane: usize) -> bool {
        self.notices.get(lane).is_some_and(|n| !n.is_empty())
    }

    /// Instrument `lane`'s rows, by `usable_from`.
    pub fn notices(&self, lane: usize) -> &[GateNotice] {
        self.notices.get(lane).map_or(&[], Vec::as_slice)
    }

    /// Whether a delisting notice of instrument `lane` is usable in the decision of `day`
    /// (Date32): its latest row usable by then states the delisting. A later decision day
    /// never loses it unless a row withdraws it; a decision day before the row's
    /// `usable_from` does not see it, whatever is known later.
    #[inline]
    pub fn usable(&self, lane: usize, day: i32) -> bool {
        // Most runs have no notice at all: one check per decision row.
        if !self.any {
            return false;
        }
        let Some(own) = self.notices.get(lane) else {
            return false;
        };
        let seen = own.partition_point(|n| n.usable_from <= day);
        seen > 0 && own[seen - 1].active
    }

    /// Whether a holding of instrument `lane` that has no price row on `day` is settled (the
    /// engines cash it in at its latest close, quantity-engine.md §4.6a): a usable notice
    /// states a delisting day on or before `day`. `Some(true)` when the notice was usable
    /// before the delisting day (a sale could have been decided: the holding was not sold),
    /// `Some(false)` when it became usable on the delisting day itself (the decision day is
    /// unknown, so no sale could have been decided).
    pub fn settled(&self, lane: usize, day: i32) -> Option<bool> {
        let notice = self.usable_notice(lane, day)?;
        let delisting = notice.delisting_date?;
        (delisting <= day).then_some(notice.usable_from < delisting)
    }

    /// The row that makes [`DelistingGate::usable`] true on `day`: the one that states the
    /// delisting (a date), else the latest row usable by then.
    pub fn usable_notice(&self, lane: usize, day: i32) -> Option<GateNotice> {
        let own = self.notices.get(lane)?;
        let seen = own.partition_point(|n| n.usable_from <= day);
        let rows = &own[..seen];
        rows.last().filter(|n| n.active).map(|last| {
            rows.iter()
                .rev()
                .find(|n| n.active && n.delisting_date.is_some())
                .copied()
                .unwrap_or(*last)
        })
    }
}

/// One `supervision_events` row of an instrument.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SupervisionEvent {
    /// The first decision day that may use the row (the table's key).
    pub usable_from: i32,
    /// The day of the designation or of the release.
    pub event_date: i32,
    /// [`EVENT_CONFIRMING`], [`EVENT_REVIEWING`] or [`EVENT_RELEASED`].
    pub event: u8,
    /// The row is in force; a cancelled row is not read.
    pub active: bool,
}

/// Which instruments are under supervision (監理銘柄), as a trading rule reads it
/// (docs/spec/data.md §4.11): an instrument is supervised on a decision day when its latest
/// event usable by then is a designation. Built once per run, as [`DelistingGate`] is.
#[derive(Clone, Default, Debug)]
pub struct SupervisionGate {
    /// Per instrument, its events by `usable_from` (empty without an event).
    events: Vec<Vec<SupervisionEvent>>,
    any: bool,
}

impl SupervisionGate {
    /// The events of `ids` (all dates). A Data Plane without the relation gives an empty gate.
    pub fn new(view: &View, ids: &[&str]) -> SupervisionGate {
        let cache = view.supervision_cache.get_or_init(|| {
            let all: Vec<&str> = view.instrument_ids().collect();
            let selection = view.supervision_events(&all, Date(i32::MIN), Date(i32::MAX));
            let mut by_id = HashMap::new();
            for (i, id) in all.iter().enumerate() {
                let mut own = Vec::new();
                for chunk in selection.chunks(i) {
                    let columns = SupervisionColumns::new(&chunk);
                    for (row, &usable_from) in columns.usable_from.iter().enumerate() {
                        own.push(SupervisionEvent {
                            usable_from,
                            event_date: columns.event_date(row),
                            event: columns.event[row],
                            active: columns.status[row] == STATUS_ACTIVE,
                        });
                    }
                }
                if !own.is_empty() {
                    own.sort_by_key(|e| e.usable_from);
                    by_id.insert((*id).to_owned(), own);
                }
            }
            by_id
        });
        let mut any = false;
        let events = ids
            .iter()
            .map(|id| {
                let own = cache.get(*id).cloned().unwrap_or_default();
                any |= !own.is_empty();
                own
            })
            .collect();
        SupervisionGate { events, any }
    }

    /// A gate that finds no event (for a run that does not apply the rule).
    pub fn none() -> SupervisionGate {
        SupervisionGate::default()
    }

    /// Whether any instrument has an event.
    pub fn any(&self) -> bool {
        self.any
    }

    /// Instrument `lane`'s events, by `usable_from`.
    pub fn events(&self, lane: usize) -> &[SupervisionEvent] {
        self.events.get(lane).map_or(&[], Vec::as_slice)
    }

    /// Whether instrument `lane` is supervised in the decision of `day` (Date32): the latest
    /// event usable by then is a designation. A decision day before an event's `usable_from`
    /// does not see it, whatever is known later.
    #[inline]
    pub fn supervised(&self, lane: usize, day: i32) -> bool {
        if !self.any {
            return false;
        }
        let Some(own) = self.events.get(lane) else {
            return false;
        };
        let seen = own.partition_point(|e| e.usable_from <= day);
        seen > 0 && own[seen - 1].active && own[seen - 1].event != EVENT_RELEASED
    }
}
