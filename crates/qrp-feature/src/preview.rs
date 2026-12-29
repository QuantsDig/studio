//! Feature Preview (docs/spec/feature.md §2.3, §3, §4): a temporary evaluation of one
//! checked source over the published view, with the `qrp-dsl` evaluator that Strategy
//! Preview uses. Nothing is written anywhere.

use std::collections::BTreeMap;

use qrp_data::{BarColumns, CalendarColumns, ClassificationColumns, Date, View};
use qrp_dsl::{
    EvalError, Interface, Program, Request, Targets, evaluate, ordinary_stock, qualify_day,
};
use serde::Serialize;

/// What to show: one instrument, one group key, or the market.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Target {
    Instrument(String),
    Group(String),
    Market,
}

impl Target {
    fn targets(&self) -> Targets {
        match self {
            Target::Instrument(id) => Targets::Instruments(vec![id.clone()]),
            Target::Group(key) => Targets::Groups(vec![key.clone()]),
            Target::Market => Targets::Market,
        }
    }
}

/// One Preview: output observation days `from..=to` and the target. A Feature does not
/// read the Settings: its population skips the buying rules (population.md, user decision
/// 2026-10-21), so the values do not depend on the budget.
#[derive(Clone, PartialEq, Debug)]
pub struct PreviewRequest {
    pub from: Date,
    pub to: Date,
    pub target: Target,
}

/// A Preview that cannot run; nothing was computed for it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PreviewError {
    pub code: &'static str,
    pub message: String,
}

impl From<EvalError> for PreviewError {
    fn from(error: EvalError) -> PreviewError {
        PreviewError {
            code: error.code,
            message: error.message,
        }
    }
}

impl std::fmt::Display for PreviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

/// One output day. `value` is `None` exactly when `reason` is set; a condition is 1 / 0.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Point {
    pub day: Date,
    /// Equal to the day's `decision_time` (S 18:00 JST = 09:00 UTC).
    pub available_time: String,
    pub value: Option<f64>,
    pub reason: Option<&'static str>,
    pub admitted: Option<u32>,
    pub excluded: Option<u32>,
}

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct RangeHint {
    /// The first output observation day; `None` when the period has no session.
    pub first_output_day: Option<Date>,
    /// Sessions read before the first output day as warm-up.
    pub warmup_observations: usize,
}

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Preview {
    pub points: Vec<Point>,
    /// The instrument's unadjusted close per output day, for display only (Instrument).
    pub source_close: Option<Vec<Option<f64>>>,
    pub range_hint: RangeHint,
}

/// The decision time of observation day `day`: 18:00 JST, the same day 09:00 UTC.
pub fn decision_time(day: Date) -> String {
    format!("{day}T09:00:00Z")
}

fn has_primary(program: &Program) -> bool {
    program.source().decls.iter().any(|d| d.primary)
}

pub fn preview(
    view: &View,
    program: &Program,
    request: &PreviewRequest,
) -> Result<Preview, PreviewError> {
    if request.from > request.to {
        return Err(PreviewError {
            code: "INVALID_RANGE",
            message: "開始日は終了日以前にしてください".into(),
        });
    }
    let mut points = Vec::new();
    let evaluation = evaluate(
        program,
        view,
        &Request {
            from: request.from,
            to: request.to,
            targets: request.target.targets(),
            primary_admission: true,
        },
        // One target: its windows in day order.
        |lane| {
            points.extend((0..lane.values.len()).map(|t| Point {
                day: Date(0),
                available_time: String::new(),
                value: lane.reasons[t].is_none().then_some(lane.values[t]),
                reason: lane.reasons[t].map(|r| r.code()),
                admitted: lane.admitted.map(|a| a[t]),
                excluded: lane.excluded.map(|e| e[t]),
            }));
        },
    )?;
    for (point, day) in points.iter_mut().zip(&evaluation.sessions) {
        point.day = *day;
        point.available_time = decision_time(*day);
    }
    let source_close = match &request.target {
        Target::Instrument(id) => Some(closes(view, id, &evaluation.sessions)),
        _ => None,
    };
    Ok(Preview {
        points,
        source_close,
        range_hint: RangeHint {
            first_output_day: evaluation.sessions.first().copied(),
            warmup_observations: evaluation.warmup_sessions,
        },
    })
}

/// The unadjusted close of `id` on each of `sessions` (`None` without a row).
fn closes(view: &View, id: &str, sessions: &[Date]) -> Vec<Option<f64>> {
    let mut out = vec![None; sessions.len()];
    let (Some(first), Some(last)) = (sessions.first(), sessions.last()) else {
        return out;
    };
    for chunks in view.daily_market(&[id], *first, *last).to_vecs() {
        for chunk in chunks {
            let bars = BarColumns::new(&chunk);
            for (row, day) in bars.session_dates.iter().enumerate() {
                if let Ok(t) = sessions.binary_search(&Date(*day)) {
                    out[t] = Some(bars.close[row]);
                }
            }
        }
    }
    out
}

/// One member of the day's population.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Member {
    pub instrument_id: String,
    /// The day's `sector33` key (the latest classification row on or before the day).
    pub group_key: Option<String>,
}

/// The selected day's detail (docs/spec/feature.md §1 「選択日の詳細」).
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct Evidence {
    pub day: Date,
    /// The day's population (of the target group for a Group target), by instrument id.
    pub members: Vec<Member>,
    pub admitted: Option<u32>,
    pub excluded: Option<u32>,
    pub value: Option<f64>,
    pub reason: Option<&'static str>,
}

/// The population of one day and the target's value and counts on that day.
///
/// The population is the universe (population.md; without the buying rules) for a source with
/// `primary`, otherwise the instruments observed in every declared input that day (dsl.md
/// §5).
pub fn evidence(
    view: &View,
    program: &Program,
    target: &Target,
    day: Date,
) -> Result<Evidence, PreviewError> {
    let preview = preview(
        view,
        program,
        &PreviewRequest {
            from: day,
            to: day,
            target: target.clone(),
        },
    )?;
    let Some(point) = preview.points.into_iter().find(|p| p.day == day) else {
        return Err(PreviewError {
            code: "NOT_A_SESSION",
            message: format!("{day} は観測市場日ではありません"),
        });
    };
    let ids: Vec<&str> = view.instrument_ids().collect();
    let keys = group_keys(view, &ids, day);
    let members: Vec<bool> = if has_primary(program) {
        qualify_day(view, day, None)
            .iter()
            .map(|q| q.eligible == Some(true))
            .collect()
    } else {
        let interfaces: Vec<Interface> =
            program.source().decls.iter().map(|d| d.interface).collect();
        let priced = interfaces
            .contains(&Interface::EquityBar)
            .then(|| priced_on(view, &ids, day));
        (0..ids.len())
            .map(|i| {
                priced.as_ref().is_none_or(|p| p[i])
                    && (!interfaces.contains(&Interface::Sector33) || keys[i].is_some())
            })
            .collect()
    };
    let mut out: Vec<Member> = ids
        .iter()
        .enumerate()
        .filter(|(i, _)| members[*i])
        .filter(|(i, _)| match target {
            Target::Group(key) => keys[*i] == Some(key.as_str()),
            _ => true,
        })
        .map(|(i, id)| Member {
            instrument_id: (*id).to_owned(),
            group_key: keys[i].map(str::to_owned),
        })
        .collect();
    out.sort_by(|a, b| a.instrument_id.cmp(&b.instrument_id));
    Ok(Evidence {
        day,
        members: out,
        admitted: point.admitted,
        excluded: point.excluded,
        value: point.value,
        reason: point.reason,
    })
}

/// Whether each instrument has a `daily_market` row on `day`.
fn priced_on(view: &View, ids: &[&str], day: Date) -> Vec<bool> {
    let market = view.daily_market(ids, day, day);
    (0..market.len())
        .map(|i| market.chunks(i).any(|c| !c.is_empty()))
        .collect()
}

/// The `sector33` key of each instrument on `day`: the latest classification row whose
/// `effective_from` is on or before the day (dsl.md §5).
fn group_keys<'v>(view: &'v View, ids: &[&str], day: Date) -> Vec<Option<&'v str>> {
    let classification = view.classification(ids, Date(i32::MIN), day);
    (0..classification.len())
        .map(|i| {
            let mut latest: Option<(i32, Option<&'v str>)> = None;
            // The row in effect on `day`; the history before it is not read.
            for chunk in classification.chunks_from(i, day) {
                let columns = ClassificationColumns::new(&chunk);
                for (row, from) in columns.effective_from.iter().enumerate() {
                    if latest.is_none_or(|(d, _)| *from >= d) {
                        latest = Some((*from, columns.sector33_code.get(row)));
                    }
                }
            }
            latest.and_then(|(_, key)| key)
        })
        .collect()
}

/// An instrument the screen can choose, with its latest name.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct InstrumentChoice {
    pub instrument_id: String,
    pub code: Option<String>,
    pub name: Option<String>,
    /// Whether any classification row is of an ordinary domestic stock (population.md §4
    /// rules 4–5), so the universe can hold it on some day; false for ETFs, REITs and the
    /// like, which no expression or Strategy ever reads.
    pub stock: bool,
    /// Whether the source still has a row for it on the last priced day, priced or not (a
    /// day without a trade is still listed); false for what has left the market by then.
    pub listed_at_last: bool,
}

/// A group key the screen can choose.
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct GroupChoice {
    pub key: String,
    pub name: Option<String>,
}

/// What the Preview targets and periods can be (docs/spec/feature.md §3).
#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct PreviewContext {
    /// The calendar's observed market days up to the last priced day: the warm-up and the
    /// output days are counted on these.
    pub sessions: Vec<Date>,
    /// The first and last day with a priced row.
    pub first: Option<Date>,
    pub last: Option<Date>,
    pub instruments: Vec<InstrumentChoice>,
    pub groups: Vec<GroupChoice>,
    /// The first instrument by `instrument_id` in the universe on `last`; `None`
    /// when there is none.
    pub default_instrument: Option<String>,
}

pub fn context(view: &View) -> PreviewContext {
    let coverage = view.daily_market_coverage();
    let last = coverage.map(|c| c.last);
    let mut sessions = Vec::new();
    if let Some(last) = last {
        let calendar = view.calendar(Date(i32::MIN), last);
        for chunk in &calendar {
            let columns = CalendarColumns::new(chunk);
            sessions.extend(
                columns
                    .session_dates
                    .iter()
                    .zip(columns.division.iter())
                    .filter(|(_, division)| matches!(**division, 1 | 2))
                    .map(|(d, _)| Date(*d)),
            );
        }
        sessions.sort();
        sessions.dedup();
    }
    let ids: Vec<&str> = view.instrument_ids().collect();
    let until = last.unwrap_or(Date(i32::MAX));
    let mut groups: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut instruments: Vec<InstrumentChoice> = Vec::with_capacity(ids.len());
    let classification = view.classification(&ids, Date(i32::MIN), until);
    let priced_last = view.daily_market(&ids, until, until);
    let unpriced_last = view.source_null_ohlc(&ids, until, until);
    for (i, id) in ids.iter().enumerate() {
        let chunks = classification.to_vec(i);
        let columns: Vec<ClassificationColumns<'_>> =
            chunks.iter().map(ClassificationColumns::new).collect();
        // The row of the latest `effective_from` (the later row on a tie): its code and name
        // are read once, after the loop, not at every row.
        let mut latest: Option<(i32, usize, usize)> = None;
        let mut stock = false;
        // The sector of the row before: a row that repeats it adds nothing to `groups`.
        let mut previous_sector: Option<(&str, Option<&str>)> = None;
        for (chunk, columns) in columns.iter().enumerate() {
            for (row, from) in columns.effective_from.iter().enumerate() {
                if let Some(key) = columns.sector33_code.get(row) {
                    let name = columns.sector33_name.get(row);
                    if previous_sector != Some((key, name)) {
                        previous_sector = Some((key, name));
                        match groups.get_mut(key) {
                            Some(entry) => {
                                if name.is_some() && entry.as_deref() != name {
                                    *entry = name.map(str::to_owned);
                                }
                            }
                            None => {
                                groups.insert(key.to_owned(), name.map(str::to_owned));
                            }
                        }
                    }
                }
                if !stock && let Some(code) = columns.code.get(row) {
                    stock = ordinary_stock(id, code, columns.product_category.get(row));
                }
                if latest.is_none_or(|(d, _, _)| *from >= d) {
                    latest = Some((*from, chunk, row));
                }
            }
        }
        let latest = latest
            .map(|(_, chunk, row)| (columns[chunk].code.get(row), columns[chunk].name.get(row)));
        instruments.push(InstrumentChoice {
            instrument_id: (*id).to_owned(),
            code: latest.and_then(|l| l.0).map(str::to_owned),
            name: latest.and_then(|l| l.1).map(str::to_owned),
            stock,
            listed_at_last: priced_last.chunks(i).next().is_some()
                || unpriced_last.chunks(i).next().is_some(),
        });
    }
    instruments.sort_by(|a, b| a.instrument_id.cmp(&b.instrument_id));
    let default_instrument = last.and_then(|last| {
        qualify_day(view, last, None)
            .into_iter()
            .filter(|q| q.eligible == Some(true))
            .map(|q| q.instrument_id)
            .min()
    });
    PreviewContext {
        sessions,
        first: coverage.map(|c| c.first),
        last,
        instruments,
        groups: groups
            .into_iter()
            .map(|(key, name)| GroupChoice { key, name })
            .collect(),
        default_instrument,
    }
}
