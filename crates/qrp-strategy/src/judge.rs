//! Today's judgement (strategy.md §6, the live job of runtime.md §3): a saved Strategy's
//! decisions on the view's last observation day, as the Preview of that one day makes
//! them. The roles resume from the derived store's states when it holds them (the daily
//! batch stores them for every saved Strategy with its declared parameter values), so the
//! judgement takes the same time whatever the length of the history.

use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::path::Path;

use qrp_data::{Date, View};
use qrp_dsl::{ParamValue, Settings};
use qrp_engine::{Costs, Decimal};

use crate::area::{DecisionRow, PreviewArea};
use crate::definition::{Definition, Strategy};
use crate::preview::{PreviewError, PreviewRequest, preview, sessions};

/// The decisions of one observation day.
#[derive(Clone, PartialEq, Debug)]
pub struct Judgement {
    /// The observation day: the view's last day with daily rows.
    pub day: Date,
    /// Every declared parameter's value used (the declared values unless overridden).
    pub parameters: Vec<(String, ParamValue)>,
    pub entry_threshold: f64,
    /// The purchase candidates of the day, the highest Entry first (then by instrument
    /// id): the rows whose outcome is `CANDIDATE`, or `INSUFFICIENT_CURRENT_CASH` when an
    /// account holding only the Settings' budget would not reach them.
    pub candidates: Vec<DecisionRow>,
    /// The instruments whose Exit holds on the day (a holder sells them at the next open),
    /// by instrument id.
    pub exits: Vec<String>,
    /// The day's decision rows by outcome code.
    pub outcomes: BTreeMap<&'static str, usize>,
}

/// Judges the view's last observation day with `definition`; `overrides` replace declared
/// parameter values (none: the declared values, as the derived store holds them). The
/// Preview of that day runs with no holdings, the Settings' budget as cash and no costs, and
/// holds at most `max_positions` (none: no limit; the Strategy has none), and writes its facts to `area` (a directory owned by this call, which the caller
/// removes).
pub fn judge(
    view: &View,
    definition: &Definition,
    overrides: &[(&str, ParamValue)],
    settings: Settings,
    max_positions: Option<u32>,
    area: &Path,
) -> Result<Judgement, PreviewError> {
    judge_with_cash(
        view,
        definition,
        overrides,
        settings,
        Decimal::from(settings.target_gross_budget_jpy),
        max_positions,
        area,
    )
}

/// [`judge`] with the cash of the day given, for Settings whose budget follows the cash
/// (`NO_BUDGET_CAP`: the budget says no amount): the saved fixed budget is the cash then.
pub fn judge_with_cash(
    view: &View,
    definition: &Definition,
    overrides: &[(&str, ParamValue)],
    settings: Settings,
    cash: Decimal,
    max_positions: Option<u32>,
    area: &Path,
) -> Result<Judgement, PreviewError> {
    let strategy = Strategy::compile(definition, overrides).map_err(|diagnostics| {
        let first = diagnostics[0].diagnostic.clone();
        PreviewError {
            code: first.code,
            message: first.message,
            diagnostics,
            session: None,
            in_decision: false,
        }
    })?;
    let parameters: Vec<(String, ParamValue)> = strategy
        .parameter_names()
        .into_iter()
        .filter_map(|name| Some((name.to_owned(), strategy.entry.parameter_value(name)?)))
        .collect();
    let empty = || PreviewError {
        code: "PRIMARY_POPULATION_PERIOD_EMPTY",
        message: "日足のある観測市場日がありません".into(),
        diagnostics: Vec::new(),
        session: None,
        in_decision: false,
    };
    let last = view.daily_market_coverage().ok_or_else(empty)?.last;
    let day = *sessions(view, Date(i32::MIN), last)
        .last()
        .ok_or_else(empty)?;
    let request = PreviewRequest {
        holding: crate::Holding {
            max_positions,
            ..Default::default()
        },
        from: day,
        to: day,
        initial_cash: cash,
        costs: Costs {
            commission_rate: 0.0,
            slippage_bps: 0.0,
            withholding_tax: false,
        },
        settings,
        sizing: crate::providers::TACHIBANA,
        provider: crate::providers::Provider::Rate,
        record_volume: false,
    };
    let named: Vec<(&str, ParamValue)> = parameters.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    preview(view, definition, &named, &request, area, |_| {
        ControlFlow::Continue(())
    })?;
    let rows = PreviewArea::open(area)
        .and_then(|a| a.last_day_decisions())
        .map_err(|error| PreviewError {
            code: "STRATEGY_PREVIEW_AREA_UNAVAILABLE",
            message: format!("試算の一時領域を読めません: {error}"),
            diagnostics: Vec::new(),
            session: None,
            in_decision: false,
        })?;
    let mut outcomes: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut exits = Vec::new();
    let mut candidates = Vec::new();
    for row in rows {
        *outcomes.entry(row.outcome).or_default() += 1;
        if row.exit.value.is_some_and(|v| v != 0.0) {
            exits.push(row.instrument_id.clone());
        }
        if matches!(row.outcome, "CANDIDATE" | "INSUFFICIENT_CURRENT_CASH") {
            candidates.push(row);
        }
    }
    candidates.sort_by(|a, b| {
        let entry = |r: &DecisionRow| r.entry.value.unwrap_or(f64::NEG_INFINITY);
        entry(b)
            .total_cmp(&entry(a))
            .then_with(|| a.instrument_id.cmp(&b.instrument_id))
    });
    Ok(Judgement {
        day,
        parameters,
        entry_threshold: strategy.entry_threshold,
        candidates,
        exits,
        outcomes,
    })
}
