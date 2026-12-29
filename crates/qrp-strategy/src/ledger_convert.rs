//! The shares a ledger holds across the splits and consolidations of the instruments it filled.
//!
//! The ledger of an operation bound to an account is the fills of its orders, as the provider
//! reported them: what it stores is never rewritten. The broker converts a holding on the day
//! of a split or a consolidation, and the computation (the twin) converts its own; a ledger
//! that only adds and subtracts fills would hold the shares of the day they were bought. So the
//! shares are converted when the ledger is read: every `adjustment_factor` row of the Data Plane
//! (a day without a price row included) after the session a fill was made on turns the shares
//! held that day into the new shares, by the conversion the engine makes
//! ([`qrp_engine::ShareConversion`]: whole shares cut off, the fraction paid in cash by the
//! broker is not in the ledger). A fill of the session of a conversion is not converted: the
//! shares are bought at that open, after the conversion (quantity-engine.md §4.5).

use std::collections::BTreeMap;

use qrp_data::{Date, FactorColumns, View};
use qrp_engine::ShareConversion;

use crate::bound::BoundSide;
use crate::operation::{LedgerBook, LedgerKind, LedgerRow};

/// The conversions of shares of the instruments of a ledger, by instrument, oldest first.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct LedgerConversions {
    by_instrument: BTreeMap<String, Vec<(Date, ShareConversion)>>,
}

/// The session a fill of an order decided on `decision_day` is made on: the next session by the
/// rule calendar (the orders are for the next open).
/// The `at` of a ledger's fill row is when the settle wrote it, not when the order was filled,
/// so the day is the rule calendar's: a day the exchange stops all day without the calendar
/// knowing (an unplanned halt) puts the fill a day early, and a conversion of the day after it
/// is converted a day too early or late. The sender and the provider's orders are also by it.
pub fn fill_session(decision_day: &str) -> Option<Date> {
    let day = Date::parse(decision_day)?;
    (1..=14)
        .map(|on| Date(day.0 + on))
        .find(|d| qrp_data::jp_is_session(*d) == Some(true))
}

impl LedgerConversions {
    /// No conversion: the ledger's shares as the fills say.
    pub fn none() -> LedgerConversions {
        LedgerConversions::default()
    }

    /// Whether no instrument has a conversion.
    pub fn is_empty(&self) -> bool {
        self.by_instrument.is_empty()
    }

    /// The conversions `view` stores, for each instrument `rows` has a fill of, on the sessions
    /// from the first of its fills up to `until` (the last session whose factor is known: the
    /// night's decision day, or the last day of the data).
    pub fn read(view: &View, rows: &[LedgerRow], until: Date) -> LedgerConversions {
        let mut first: BTreeMap<&str, Date> = BTreeMap::new();
        for row in rows.iter().filter(|r| r.kind == LedgerKind::Filled) {
            if let Some(session) = fill_session(&row.decision_day) {
                let at = first.entry(row.instrument_id.as_str()).or_insert(session);
                *at = (*at).min(session);
            }
        }
        let mut conversions = LedgerConversions::none();
        for (instrument, from) in first {
            if from > until {
                continue;
            }
            let mut found = Vec::new();
            for chunks in view.daily_adjustment(&[instrument], from, until).to_vecs() {
                for chunk in &chunks {
                    let columns = FactorColumns::new(chunk);
                    for (row, day) in columns.session_dates.iter().enumerate() {
                        let Some(factor) = columns.adjustment_factor.get(row) else {
                            continue;
                        };
                        if factor == 1.0 {
                            continue;
                        }
                        if let Ok(Some(conversion)) = ShareConversion::of(factor) {
                            found.push((Date(*day), conversion));
                        }
                    }
                }
            }
            if !found.is_empty() {
                found.sort_by_key(|(day, _)| *day);
                conversions
                    .by_instrument
                    .insert(instrument.to_owned(), found);
            }
        }
        conversions
    }

    /// A conversion made on `day` for `instrument` (for a test, or a caller that has the factors).
    pub fn with(mut self, instrument: &str, day: Date, conversion: ShareConversion) -> Self {
        let list = self.by_instrument.entry(instrument.to_owned()).or_default();
        list.push((day, conversion));
        list.sort_by_key(|(day, _)| *day);
        self
    }
}

/// [`crate::ledger_book`] with the shares converted by `conversions`. The cash is the fills'
/// alone (the fraction of a share a consolidation pays in cash is not in the ledger).
pub fn ledger_book_converted(
    rows: &[LedgerRow],
    allotment: f64,
    conversions: &LedgerConversions,
) -> LedgerBook {
    enum Event<'a> {
        Convert(ShareConversion),
        Fill(&'a LedgerRow),
    }
    /// Where an event stands in time: the session, conversion (0) before fill (1), the line.
    type Place = (Date, u8, u64);
    let mut book = LedgerBook {
        cash: allotment,
        ..LedgerBook::default()
    };
    let number = |text: &Option<String>| {
        text.as_deref()
            .and_then(|t| t.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    // Per instrument, in time: a conversion of a session comes before the fills of that session.
    let mut timeline: BTreeMap<&str, Vec<(Place, Event)>> = BTreeMap::new();
    for row in rows.iter().filter(|r| r.kind == LedgerKind::Filled) {
        let amount = row.quantity as f64 * number(&row.price);
        match row.side {
            BoundSide::Buy => book.cash -= amount,
            BoundSide::Sell => book.cash += amount,
        }
        book.cash -= number(&row.fee);
        book.fills += 1;
        // A fill whose session is not known is after every conversion.
        let day = fill_session(&row.decision_day).unwrap_or(Date(i32::MAX));
        timeline
            .entry(row.instrument_id.as_str())
            .or_default()
            .push(((day, 1, row.n), Event::Fill(row)));
    }
    for (instrument, events) in &mut timeline {
        if let Some(list) = conversions.by_instrument.get(*instrument) {
            for (day, conversion) in list {
                events.push(((*day, 0, 0), Event::Convert(*conversion)));
            }
        }
        events.sort_by_key(|(key, _)| *key);
        let mut held = 0u64;
        for (_, event) in events.iter() {
            match event {
                Event::Convert(conversion) => {
                    held = u64::try_from(conversion.shares(held).0).unwrap_or(u64::MAX);
                }
                Event::Fill(row) => match row.side {
                    BoundSide::Buy => held += row.quantity,
                    BoundSide::Sell => held = held.saturating_sub(row.quantity),
                },
            }
        }
        if held > 0 {
            book.held.insert((*instrument).to_owned(), held);
        }
    }
    book
}
