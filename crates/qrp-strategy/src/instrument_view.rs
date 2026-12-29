//! The instrument view's reads (strategy.md §1): the label and search of an instrument and
//! the closes around a period. Display only; no decision reads them.

use qrp_data::{BarColumns, ClassificationColumns, Date, FactorColumns, View};

use crate::preview::sessions;

/// Observed market days shown around the period in the instrument view (strategy.md §1).
pub const PRICE_MARGIN_SESSIONS: usize = 30;

/// One close of the instrument view. Display only; never used for a decision.
#[derive(Clone, PartialEq, Debug, serde::Serialize)]
pub struct PricePoint {
    pub day: String,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
}

/// A day of the instrument view whose stored `adjustment_factor` is not 1 (a split or a
/// reverse split takes effect that day). Display only.
#[derive(Clone, PartialEq, Debug, serde::Serialize)]
pub struct SplitPoint {
    pub day: String,
    pub factor: f64,
}

/// The instrument view's closes around the period and the split days among them.
#[derive(Clone, PartialEq, Debug, serde::Serialize)]
pub struct PriceWindow {
    pub prices: Vec<PricePoint>,
    pub splits: Vec<SplitPoint>,
}

/// The instrument's code and name of its latest classification row up to `until`.
pub fn instrument_label(
    view: &View,
    instrument_id: &str,
    until: Date,
) -> (Option<String>, Option<String>) {
    let mut latest: Option<(i32, Option<String>, Option<String>)> = None;
    // Only the row in effect on `until` is read, not the history before it.
    let classification = view.classification(&[instrument_id], Date(i32::MIN), until);
    {
        for chunk in classification.chunks_from(0, until) {
            let columns = ClassificationColumns::new(&chunk);
            for (row, from) in columns.effective_from.iter().enumerate() {
                if latest.as_ref().is_none_or(|(d, _, _)| *from >= *d) {
                    latest = Some((
                        *from,
                        columns.code.get(row).map(str::to_owned),
                        columns.name.get(row).map(str::to_owned),
                    ));
                }
            }
        }
    }
    latest.map_or((None, None), |(_, code, name)| (code, name))
}

/// One instrument of [`instrument_search`].
#[derive(Clone, PartialEq, Debug, serde::Serialize)]
pub struct InstrumentMatch {
    pub instrument_id: String,
    pub code: Option<String>,
    /// The name in effect on the last day asked for.
    pub name: Option<String>,
    /// The other names it had before (a company renamed), newest first.
    pub former_names: Vec<String>,
}

/// The text a search compares: full-width ASCII (ＡＢＣ１２３) as half-width, then lower case.
fn search_fold(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            '\u{3000}' => ' ',
            c => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// The instruments whose code starts with `query` or whose name (or a former name) contains
/// it, at most `limit`, by code. `query` is trimmed; an empty one matches nothing. A code
/// matches in its 4 digits (`7203`), its 5-digit form (`72030`) or as `JP_7203`.
/// Case and full-width letters and digits are ignored (`ｔｏｙｏｔａ`, `Toyota`).
pub fn instrument_search(
    view: &View,
    query: &str,
    until: Date,
    limit: usize,
) -> Vec<InstrumentMatch> {
    let query = query.trim();
    if query.is_empty() || limit == 0 {
        return Vec::new();
    }
    let folded_query = search_fold(query);
    let upper = folded_query.to_uppercase();
    let by_code = upper.trim_start_matches("JP_");
    let mut ids: Vec<&str> = view.instrument_ids().collect();
    ids.sort_unstable();
    let mut found = Vec::new();
    for id in ids {
        let code_hit = id.trim_start_matches("JP_").starts_with(by_code);
        // A query of digits names a code: the names are not read for the other instruments.
        if !code_hit && by_code.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let mut rows: Vec<(i32, Option<String>, Option<String>)> = Vec::new();
        let classification = view.classification(&[id], Date(i32::MIN), until);
        for chunk in classification.chunks_from(0, until) {
            let columns = ClassificationColumns::new(&chunk);
            for (row, from) in columns.effective_from.iter().enumerate() {
                rows.push((
                    *from,
                    columns.code.get(row).map(str::to_owned),
                    columns.name.get(row).map(str::to_owned),
                ));
            }
        }
        rows.sort_by_key(|r| std::cmp::Reverse(r.0));
        let Some((_, code, name)) = rows.first().cloned() else {
            continue;
        };
        let mut former_names: Vec<String> = Vec::new();
        for (_, _, other) in rows.iter().skip(1) {
            if let Some(other) = other
                && Some(other) != name.as_ref()
                && !former_names.contains(other)
            {
                former_names.push(other.clone());
            }
        }
        let name_hit = name
            .iter()
            .chain(&former_names)
            .any(|n| search_fold(n).contains(&folded_query));
        if code_hit || name_hit {
            found.push(InstrumentMatch {
                instrument_id: id.to_owned(),
                code,
                name,
                former_names,
            });
            if found.len() == limit {
                break;
            }
        }
    }
    found
}

/// The instrument's traded volume on `day` in shares (unadjusted, as the daily bars store it):
/// none when the day has no bar of it or the bar has no volume. Display only.
pub fn session_volume(view: &View, instrument_id: &str, day: Date) -> Option<f64> {
    for chunks in view.daily_market(&[instrument_id], day, day).to_vecs() {
        for chunk in &chunks {
            let bars = BarColumns::new(chunk);
            if let Some(row) = bars.session_dates.iter().position(|d| *d == day.0) {
                return bars.volume.get(row);
            }
        }
    }
    None
}

/// The instrument's bars from [`PRICE_MARGIN_SESSIONS`] observed market days before
/// `from` to as many after `to` (as far as the calendar goes).
pub fn instrument_prices(view: &View, instrument_id: &str, from: Date, to: Date) -> PriceWindow {
    let all = sessions(view, Date(i32::MIN), Date(i32::MAX));
    let first = all.partition_point(|d| *d < from);
    let last = all.partition_point(|d| *d <= to);
    let start = all
        .get(first.saturating_sub(PRICE_MARGIN_SESSIONS))
        .copied()
        .unwrap_or(from);
    let end = all
        .get(
            (last + PRICE_MARGIN_SESSIONS)
                .min(all.len())
                .saturating_sub(1),
        )
        .copied()
        .unwrap_or(to)
        .max(to);
    let mut prices = Vec::new();
    for chunks in view.daily_market(&[instrument_id], start, end).to_vecs() {
        for chunk in &chunks {
            let bars = BarColumns::new(chunk);
            for (row, day) in bars.session_dates.iter().enumerate() {
                prices.push(PricePoint {
                    day: Date(*day).to_string(),
                    open: bars.open[row],
                    high: bars.high[row],
                    low: bars.low[row],
                    close: bars.close[row],
                });
            }
        }
    }
    let mut splits = Vec::new();
    for chunks in view
        .daily_adjustment(&[instrument_id], start, end)
        .to_vecs()
    {
        for chunk in &chunks {
            let columns = FactorColumns::new(chunk);
            for (row, day) in columns.session_dates.iter().enumerate() {
                if let Some(factor) = columns.adjustment_factor.get(row)
                    && factor != 1.0
                {
                    splits.push(SplitPoint {
                        day: Date(*day).to_string(),
                        factor,
                    });
                }
            }
        }
    }
    PriceWindow { prices, splits }
}
