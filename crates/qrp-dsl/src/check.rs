//! Parameter binding and the type / unit checker. Produces a [`Program`]: the parsed
//! source with every node typed under one set of parameter values.

use std::collections::{BTreeMap, BTreeSet};

use crate::canonical;
use crate::diagnostic::{Diagnostic, Span};
use crate::functions::Function;
use crate::syntax::{
    BinaryOp, Interface, Literal, Mode, NodeId, NodeKind, POSITION, ParamDecl, ParamKind,
    ParamValue, Part, Source, UnaryOp, parse_header, parse_source_bound,
};
use crate::types::{Base, Kind, Scope, Type, Unit};

/// How a field of the `equity_bar` interface is typed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FieldClass {
    Condition,
    Price,
    Volume,
    AdjustedPrice,
    AdjustedVolume,
    /// Yen amounts: the unit of `close * volume`.
    Amount,
    Ratio,
}

/// How a field of the `fx_bar` interface is typed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FxFieldClass {
    /// A price of the pair.
    Price,
    /// A whole number (a count, a part of the time).
    Int,
    Condition,
    /// A central bank's policy rate, percent per year.
    Rate,
    /// A swap as the broker tells it (yen per 10,000 units of the pair): a plain number.
    Swap,
    /// A number of futures contracts of a report of the CFTC: a plain number.
    Contracts,
}

/// Every field of the `fx_bar` interface and how it is typed. The prices without a side are
/// the middle of BID and ASK; the facts of the time are of the bar's beginning in Japan.
pub const FX_BAR_FIELDS: &[(&str, FxFieldClass)] = &[
    ("open", FxFieldClass::Price),
    ("high", FxFieldClass::Price),
    ("low", FxFieldClass::Price),
    ("close", FxFieldClass::Price),
    ("bid_open", FxFieldClass::Price),
    ("bid_high", FxFieldClass::Price),
    ("bid_low", FxFieldClass::Price),
    ("bid_close", FxFieldClass::Price),
    ("ask_open", FxFieldClass::Price),
    ("ask_high", FxFieldClass::Price),
    ("ask_low", FxFieldClass::Price),
    ("ask_close", FxFieldClass::Price),
    // ASK − BID at the close.
    ("spread", FxFieldClass::Price),
    // The 1-minute bars the bar is made of.
    ("minutes", FxFieldClass::Int),
    // 1 (Monday) ..= 7 (Sunday).
    ("weekday", FxFieldClass::Int),
    // 0 ..= 23, and the minute of the day 0 ..= 1439.
    ("hour", FxFieldClass::Int),
    ("minute_of_day", FxFieldClass::Int),
    // The same on London's and New York's own clocks (daylight saving time included).
    ("london_hour", FxFieldClass::Int),
    ("london_minute_of_day", FxFieldClass::Int),
    ("new_york_hour", FxFieldClass::Int),
    ("new_york_minute_of_day", FxFieldClass::Int),
    ("gotobi", FxFieldClass::Condition),
    ("month_end", FxFieldClass::Condition),
    // The bar begins on a day the exchange in Japan is open ([`crate::JpDays`]).
    ("jp_business_day", FxFieldClass::Condition),
    // The bar is the first to read the newest ended bar of a longer frame (`d1.is_new`).
    ("is_new", FxFieldClass::Condition),
    // The policy rates of the pair's two currencies, percent per year, as known at the
    // bar's beginning ([`qrp_data::PolicyRates`]): `USD_JPY`'s base is USD, its quote JPY.
    ("base_rate", FxFieldClass::Rate),
    ("quote_rate", FxFieldClass::Rate),
    // The swap GMOコイン tells for the bar's day in Japan, as known by the day the bar
    // begins ([`qrp_data::FxSwaps`]): for a bought and a sold position, and the days it is
    // for.
    ("swap_buy", FxFieldClass::Swap),
    ("swap_sell", FxFieldClass::Swap),
    ("swap_days", FxFieldClass::Int),
    // The CFTC's Commitments of Traders of the futures of the pair's base and quote
    // currencies (the dollar: the dollar index's), the latest report known by the day the
    // bar begins ([`qrp_data::Cot`]; the columns of [`qrp_data::COT_COLUMNS`]), and the days
    // from that report's date to the bar's day.
    ("base_cot_open_interest", FxFieldClass::Contracts),
    ("base_cot_noncomm_long", FxFieldClass::Contracts),
    ("base_cot_noncomm_short", FxFieldClass::Contracts),
    ("base_cot_comm_long", FxFieldClass::Contracts),
    ("base_cot_comm_short", FxFieldClass::Contracts),
    ("base_cot_dealer_long", FxFieldClass::Contracts),
    ("base_cot_dealer_short", FxFieldClass::Contracts),
    ("base_cot_asset_long", FxFieldClass::Contracts),
    ("base_cot_asset_short", FxFieldClass::Contracts),
    ("base_cot_lev_long", FxFieldClass::Contracts),
    ("base_cot_lev_short", FxFieldClass::Contracts),
    ("quote_cot_open_interest", FxFieldClass::Contracts),
    ("quote_cot_noncomm_long", FxFieldClass::Contracts),
    ("quote_cot_noncomm_short", FxFieldClass::Contracts),
    ("quote_cot_comm_long", FxFieldClass::Contracts),
    ("quote_cot_comm_short", FxFieldClass::Contracts),
    ("quote_cot_dealer_long", FxFieldClass::Contracts),
    ("quote_cot_dealer_short", FxFieldClass::Contracts),
    ("quote_cot_asset_long", FxFieldClass::Contracts),
    ("quote_cot_asset_short", FxFieldClass::Contracts),
    ("quote_cot_lev_long", FxFieldClass::Contracts),
    ("quote_cot_lev_short", FxFieldClass::Contracts),
    // The same of the report before that one (of the reports known by the bar's day).
    ("base_cot_prev_open_interest", FxFieldClass::Contracts),
    ("base_cot_prev_noncomm_long", FxFieldClass::Contracts),
    ("base_cot_prev_noncomm_short", FxFieldClass::Contracts),
    ("base_cot_prev_comm_long", FxFieldClass::Contracts),
    ("base_cot_prev_comm_short", FxFieldClass::Contracts),
    ("base_cot_prev_dealer_long", FxFieldClass::Contracts),
    ("base_cot_prev_dealer_short", FxFieldClass::Contracts),
    ("base_cot_prev_asset_long", FxFieldClass::Contracts),
    ("base_cot_prev_asset_short", FxFieldClass::Contracts),
    ("base_cot_prev_lev_long", FxFieldClass::Contracts),
    ("base_cot_prev_lev_short", FxFieldClass::Contracts),
    ("quote_cot_prev_open_interest", FxFieldClass::Contracts),
    ("quote_cot_prev_noncomm_long", FxFieldClass::Contracts),
    ("quote_cot_prev_noncomm_short", FxFieldClass::Contracts),
    ("quote_cot_prev_comm_long", FxFieldClass::Contracts),
    ("quote_cot_prev_comm_short", FxFieldClass::Contracts),
    ("quote_cot_prev_dealer_long", FxFieldClass::Contracts),
    ("quote_cot_prev_dealer_short", FxFieldClass::Contracts),
    ("quote_cot_prev_asset_long", FxFieldClass::Contracts),
    ("quote_cot_prev_asset_short", FxFieldClass::Contracts),
    ("quote_cot_prev_lev_long", FxFieldClass::Contracts),
    ("quote_cot_prev_lev_short", FxFieldClass::Contracts),
    ("base_cot_age", FxFieldClass::Int),
    ("quote_cot_age", FxFieldClass::Int),
];

/// Every field of the `equity_bar` interface (`s.<field>`) and how it is typed. The checker
/// reads this table, and the editor's Help is tested to list exactly these names, so a field
/// added here cannot be missing from completion.
pub const EQUITY_BAR_FIELDS: &[(&str, FieldClass)] = &[
    ("open", FieldClass::Price),
    ("high", FieldClass::Price),
    ("low", FieldClass::Price),
    ("close", FieldClass::Price),
    ("volume", FieldClass::Volume),
    ("adj_open", FieldClass::AdjustedPrice),
    ("adj_high", FieldClass::AdjustedPrice),
    ("adj_low", FieldClass::AdjustedPrice),
    ("adj_close", FieldClass::AdjustedPrice),
    ("adj_volume", FieldClass::AdjustedVolume),
    ("turnover", FieldClass::Amount),
    ("market_cap", FieldClass::Amount),
    ("adjustment_factor", FieldClass::Ratio),
    ("topix100", FieldClass::Condition),
    ("loanable", FieldClass::Condition),
    ("market_code", FieldClass::Ratio),
    ("disclosed", FieldClass::Condition),
    // 決算短信 (`fins`): yen amounts, yen per share, and changes.
    ("sales", FieldClass::Amount),
    ("op", FieldClass::Amount),
    ("np", FieldClass::Amount),
    ("f_sales", FieldClass::Amount),
    ("f_op", FieldClass::Amount),
    ("f_np", FieldClass::Amount),
    ("eq", FieldClass::Amount),
    ("ta", FieldClass::Amount),
    ("cfo", FieldClass::Amount),
    ("cfi", FieldClass::Amount),
    ("cff", FieldClass::Amount),
    ("cash_eq", FieldClass::Amount),
    // What the latest results' statement says of itself: the accounting standard (1 JP,
    // 2 US, 3 JMIS, 4 IFRS, 5 Foreign, 6 REIT), 1 when consolidated, and the number of
    // statements of the same period and year that followed the first.
    ("accounting_standard", FieldClass::Ratio),
    ("consolidated", FieldClass::Ratio),
    ("restated", FieldClass::Ratio),
    ("eps", FieldClass::Price),
    ("f_eps", FieldClass::Price),
    ("bps", FieldClass::Price),
    ("div", FieldClass::Price),
    ("f_div", FieldClass::Price),
    ("sales_yoy", FieldClass::Ratio),
    ("op_yoy", FieldClass::Ratio),
    ("np_yoy", FieldClass::Ratio),
    ("op_vs_forecast", FieldClass::Ratio),
    ("np_vs_forecast", FieldClass::Ratio),
    ("f_op_rev", FieldClass::Ratio),
    ("f_np_rev", FieldClass::Ratio),
    ("roe", FieldClass::Ratio),
    // 決算発表予定日 (`fins`, from `fins/earnings-date`): calendar days, dimensionless.
    ("earnings_in", FieldClass::Ratio),
    // The trading days (the exchange's holidays by rule) to that date: 0 on the day.
    ("earnings_in_sessions", FieldClass::Ratio),
    // The same for one quarter's date, and which quarter (1 to 4, the full year 4) comes next.
    ("earnings_in_1q", FieldClass::Ratio),
    ("earnings_in_2q", FieldClass::Ratio),
    ("earnings_in_3q", FieldClass::Ratio),
    ("earnings_in_fy", FieldClass::Ratio),
    ("next_period", FieldClass::Ratio),
    // Which quarter the latest results are of (1 to 4, the full year 4).
    ("last_period", FieldClass::Ratio),
    // 信用取引残高 (`margin_interest`): the latest balance published before the session, in
    // shares (not adjusted for splits) and in yen (told only for the days the source tells).
    ("margin_short", FieldClass::Volume),
    ("margin_long", FieldClass::Volume),
    ("margin_short_negotiable", FieldClass::Volume),
    ("margin_long_negotiable", FieldClass::Volume),
    ("margin_short_standardized", FieldClass::Volume),
    ("margin_long_standardized", FieldClass::Volume),
    ("margin_short_value", FieldClass::Amount),
    ("margin_long_value", FieldClass::Amount),
    ("margin_short_negotiable_value", FieldClass::Amount),
    ("margin_long_negotiable_value", FieldClass::Amount),
    ("margin_short_standardized_value", FieldClass::Amount),
    ("margin_long_standardized_value", FieldClass::Amount),
    // The calendar days from the day that balance is of to the session.
    ("margin_age", FieldClass::Ratio),
    // 日々公表信用取引残高 (`margin_alert`): of the row published last before the session,
    // the shares outstanding and their changes from the day before (not adjusted for
    // splits), their shares of the listed shares and the ratio of the two (percent).
    ("alert_short", FieldClass::Volume),
    ("alert_short_change", FieldClass::Volume),
    ("alert_short_ratio", FieldClass::Ratio),
    ("alert_long", FieldClass::Volume),
    ("alert_long_change", FieldClass::Volume),
    ("alert_long_ratio", FieldClass::Ratio),
    ("alert_short_long_ratio", FieldClass::Ratio),
    ("alert_short_negotiable", FieldClass::Volume),
    ("alert_short_negotiable_change", FieldClass::Volume),
    ("alert_short_standardized", FieldClass::Volume),
    ("alert_short_standardized_change", FieldClass::Volume),
    ("alert_long_negotiable", FieldClass::Volume),
    ("alert_long_negotiable_change", FieldClass::Volume),
    ("alert_long_standardized", FieldClass::Volume),
    ("alert_long_standardized_change", FieldClass::Volume),
    // The reasons that row is published for (J-Quants `PubReason`).
    ("alert_restricted", FieldClass::Condition),
    ("alert_daily_publication", FieldClass::Condition),
    ("alert_monitoring", FieldClass::Condition),
    ("alert_restricted_by_jsf", FieldClass::Condition),
    ("alert_precaution_by_jsf", FieldClass::Condition),
    ("alert_unclear", FieldClass::Condition),
    // The exchange's regulation class of that row (`TSEMrgnRegCls`, "002" is 2), and the
    // calendar days from the day its balance is of to the session.
    ("alert_regulation", FieldClass::Ratio),
    ("alert_age", FieldClass::Ratio),
    // 空売り残高報告 (`short_positions`): of the reports published before the session, the
    // positions of the reporters whose latest report tells 0.5% or more: the sum of their
    // ratios to the shares outstanding (a fraction), of their shares, their number, and the
    // calendar days since the latest report was published.
    ("short_pos_ratio", FieldClass::Ratio),
    ("short_pos_shares", FieldClass::Volume),
    ("short_pos_holders", FieldClass::Ratio),
    ("short_pos_age", FieldClass::Ratio),
    // The day's open, high, low and close of TOPIX (`index_topix`) and of the index of the
    // instrument's sector (`index_bars`, the 33 業種別 indices): index points.
    ("topix_open", FieldClass::Ratio),
    ("topix_high", FieldClass::Ratio),
    ("topix_low", FieldClass::Ratio),
    ("topix_close", FieldClass::Ratio),
    ("sector_index_open", FieldClass::Ratio),
    ("sector_index_high", FieldClass::Ratio),
    ("sector_index_low", FieldClass::Ratio),
    ("sector_index_close", FieldClass::Ratio),
    // The 33-sector code in effect (`S33`, "3700" is 3700).
    ("sector_code", FieldClass::Ratio),
    // 業種別空売り比率 (`short_ratio`): the yen sold in the instrument's sector on the last
    // day told before the session, by orders that are not short sales, by short sales under
    // the price restriction and by those outside it; and the calendar days since that day.
    ("sector_sell_ex_short", FieldClass::Amount),
    ("sector_short_restricted", FieldClass::Amount),
    ("sector_short_other", FieldClass::Amount),
    ("sector_short_age", FieldClass::Ratio),
];

/// What a program reads of the data ([`Program::reads`]).
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Reads {
    /// The interface (`Interface::interface_id`) and field of each `alias.field` the text names.
    pub fields: std::collections::BTreeSet<(&'static str, String)>,
    /// The primary import (or the dynamic population) is restricted by market division, industry,
    /// size category, or a price band on the traded close.
    pub markets: bool,
    pub sectors: bool,
    pub scales: bool,
    pub price_band: bool,
}

impl Reads {
    /// Adds what `other` reads.
    pub fn merge(&mut self, other: Reads) {
        self.fields.extend(other.fields);
        self.markets |= other.markets;
        self.sectors |= other.sectors;
        self.scales |= other.scales;
        self.price_band |= other.price_band;
    }
}

/// A field of the held position (`position.<field>`), which a Strategy's Exit and exit1 read
/// (docs/spec/strategy.md). The values come from the quantity engine at D, not from the
/// Data Plane: an expression with them is evaluated only for a held instrument, one day at
/// a time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PositionField {
    /// Sessions since the first fill (0 on the day of the fill). `Int`.
    BarsHeld,
    /// The average fill price (slippage included, commission not), per share of today.
    EntryPrice,
    /// The price of the first fill, per share of today.
    FirstEntryPrice,
    /// The highest daily high from the day of the first fill to D, per share of today.
    HighSinceEntry,
    /// The lowest daily low from the day of the first fill to D, per share of today.
    LowSinceEntry,
    /// The highest close from the day of the first fill to D, per share of today.
    CloseHighSinceEntry,
    /// Held lots (shares ÷ the trading unit, rounded down). `Int`.
    Lots,
    /// 0 before the first stage of a two-stage Exit filled, 1 after. `Int`.
    Stage,
    /// `position.snap.<name>`: the Strategy's snapshot `k` (in [`PositionTypes::snapshots`]).
    Snapshot(usize),
    /// `position.track.<name>`: the Strategy's track `k` (in [`PositionTypes::tracks`]).
    Track(usize),
}

impl PositionField {
    pub const NAMES: [&'static str; 8] = [
        "bars_held",
        "entry_price",
        "first_entry_price",
        "high_since_entry",
        "low_since_entry",
        "close_high_since_entry",
        "lots",
        "stage",
    ];

    /// The field named `field` (`snap.<name>` for a snapshot).
    pub fn parse(field: &str, types: &PositionTypes) -> Option<PositionField> {
        Some(match field {
            "bars_held" => PositionField::BarsHeld,
            "entry_price" => PositionField::EntryPrice,
            "first_entry_price" => PositionField::FirstEntryPrice,
            "high_since_entry" => PositionField::HighSinceEntry,
            "low_since_entry" => PositionField::LowSinceEntry,
            "close_high_since_entry" => PositionField::CloseHighSinceEntry,
            "lots" => PositionField::Lots,
            "stage" => PositionField::Stage,
            _ => {
                if let Some(name) = field.strip_prefix("track.") {
                    return Some(PositionField::Track(
                        types.tracks.iter().position(|(n, _)| n == name)?,
                    ));
                }
                let name = field.strip_prefix("snap.")?;
                PositionField::Snapshot(types.snapshots.iter().position(|(n, _)| n == name)?)
            }
        })
    }
}

/// What a role that may read the held position knows of it: the types of the Strategy's
/// snapshots (`snapshot <name> = <expression>`), in declaration order.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct PositionTypes {
    pub snapshots: Vec<(String, Type)>,
    /// The Strategy's tracks (`track <name> = max(<expression>)`), in declaration order.
    pub tracks: Vec<(String, Type)>,
}

/// A checked source under one binding of its parameters.
#[derive(Clone, Debug)]
pub struct Program {
    pub(crate) source: Source,
    pub(crate) values: BTreeMap<String, ParamValue>,
    pub(crate) types: Vec<Type>,
    pub(crate) statics: Vec<Option<f64>>,
    /// Per node: whether it reads the held position (a `position.*` field below it).
    positional: Vec<bool>,
    canonical: String,
    digest: String,
    /// The root's type when a group value is read per instrument
    /// ([`Program::broadcast_to_instruments`]).
    pub(crate) instrument_root: Option<Type>,
    /// The terms of a Strategy's `universe(…)` that are conditions of the data rather than
    /// attributes ([`Program::with_population`]).
    pub(crate) population: Option<std::sync::Arc<Population>>,
}

/// The dynamic part of a population (docs/spec/dsl.md §5, `universe(…)`): conditions over
/// the data, in two stages. `stage1` (no cross-sectional function) is judged for each
/// instrument on its own over the static population; `stage2` (cross-sectional functions:
/// `top_n`, `group_top_n`, `rank`, …) is counted over the instruments that pass `stage1`.
/// Both are programs of the same declarations as the role that carries them and judge an
/// instrument a member on the days they are true.
#[derive(Clone, Debug)]
pub struct Population {
    pub(crate) stage1: Option<Program>,
    pub(crate) stage2: Option<Program>,
}

/// One `universe <condition>` line of a Strategy's declarations.
struct UniverseTerm {
    text: String,
    span: Span,
}

/// `source` with the `universe <condition>` lines blanked (spaces: the spans of the rest stay
/// where they are), and those lines' conditions.
fn take_universe_terms(source: &str) -> (String, Vec<UniverseTerm>) {
    if !source.contains("universe") {
        return (source.to_owned(), Vec::new());
    }
    let mut out = String::with_capacity(source.len());
    let mut terms = Vec::new();
    let mut at = 0usize;
    for (k, line) in source.split('\n').enumerate() {
        if k > 0 {
            out.push('\n');
            at += 1;
        }
        let count = line.chars().count();
        let trimmed = line.trim();
        match trimmed.strip_prefix("universe") {
            Some(rest) if rest.starts_with(char::is_whitespace) && !rest.trim().is_empty() => {
                terms.push(UniverseTerm {
                    text: rest.trim().to_owned(),
                    span: Span::new(at, at + count),
                });
                out.extend(std::iter::repeat_n(' ', count));
            }
            _ => out.push_str(line),
        }
        at += count;
    }
    (out, terms)
}

/// The stages of the dynamic population written by `terms` (conditions of each instrument
/// over the declarations of `source`, which has no `universe` line): the terms with no
/// cross-sectional function, and the terms with one.
fn compile_population(
    source: &str,
    mode: Mode,
    values: &[(&str, ParamValue)],
    terms: &[UniverseTerm],
) -> Result<(Option<Program>, Option<Program>), Vec<Diagnostic>> {
    let header = parse_header(source, mode).map_err(|d| vec![d])?;
    let declarations: String = source.chars().take(header.offset).collect();
    let compile = |text: &str, span: Span| -> Result<Program, Vec<Diagnostic>> {
        let program = Program::compile_declared(
            &format!("{declarations}{text}"),
            mode,
            values,
            true,
            None,
            false,
            Inputs::Daily,
        )
        .map_err(|diagnostics| {
            let first = &diagnostics[0];
            vec![Diagnostic::new(
                first.code,
                format!("`universe` の項 `{}`: {}", text.trim(), first.message),
                span,
            )]
        })?;
        let ty = program.output_type();
        if ty.kind != Kind::Condition || ty.scope != Some(Scope::Instrument) {
            return Err(vec![Diagnostic::new(
                "DSL_UNIVERSE_TERM_TYPE",
                format!(
                    "`universe` の項は銘柄ごとのCondition（真偽）です（`{}` は {ty}）",
                    text.trim()
                ),
                span,
            )]);
        }
        Ok(program)
    };
    let mut stage1: Vec<(&UniverseTerm, Program)> = Vec::new();
    let mut stage2: Vec<(&UniverseTerm, Program)> = Vec::new();
    for term in terms {
        let program = compile(&term.text, term.span)?;
        if program.reads_cross_section() {
            stage2.push((term, program));
        } else {
            stage1.push((term, program));
        }
    }
    let join = |stage: Vec<(&UniverseTerm, Program)>| -> Result<Option<Program>, Vec<Diagnostic>> {
        match stage.len() {
            0 => Ok(None),
            1 => Ok(stage.into_iter().next().map(|(_, program)| program)),
            _ => {
                let text = stage
                    .iter()
                    .map(|(t, _)| format!("({})", t.text))
                    .collect::<Vec<_>>()
                    .join(" & ");
                compile(&text, stage[0].0.span).map(Some)
            }
        }
    };
    Ok((join(stage1)?, join(stage2)?))
}

/// What an expression's declarations may bind.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Inputs {
    /// The inputs of instruments and market days.
    Daily,
    /// Those, and `fx_session` ([`Program::compile_query`]).
    DailyWithFx,
    /// The bars of a currency pair only ([`BarProgram`]).
    Bars,
}

/// An expression over the bars of one currency pair in one frame (`input primary m:
/// fx_bar`): the same language, checked the same way, evaluated over the series alone
/// ([`crate::evaluate_bars`]). It reads no other input and no function that looks at other
/// instruments.
#[derive(Clone, Debug)]
pub struct BarProgram(
    /// Shared by its clones: a program is what its source says, and the runs of a search
    /// over values hold the same programs many times over.
    pub(crate) std::sync::Arc<Program>,
    pub(crate) std::sync::Arc<std::sync::OnceLock<BarReads>>,
    /// The plan last made of expressions evaluated together of which this is the first,
    /// shared by its clones ([`crate::eval::bars::KeptPlan`]).
    pub(crate) std::sync::Arc<crate::eval::bars::KeptPlan>,
    /// How deep the groups of its expression nest (the parser's count): what tells whether
    /// it can be read by name inside another ([`BarProgram::compile_naming`]).
    usize,
);

/// The longer frames and the pairs an expression over bars reads by name: a fact of the
/// expression, found once ([`BarProgram::frames`], [`BarProgram::pairs`]).
#[derive(Clone, Debug)]
pub(crate) struct BarReads {
    pub(crate) frames: Vec<qrp_data::FxFrame>,
    pub(crate) pairs: Vec<&'static str>,
    /// A policy rate is read (`m.base_rate`).
    pub(crate) rates: bool,
    /// A swap is read (`m.swap_buy`).
    pub(crate) swaps: bool,
    /// A report of the CFTC is read (`m.quote_cot_lev_long`).
    pub(crate) cot: bool,
}

/// How a source is compiled ([`Program::compile_declared`]'s choices).
#[derive(Clone, Copy)]
struct How<'a> {
    shared: bool,
    position: Option<&'a PositionTypes>,
    key_root: bool,
    inputs: Inputs,
}

impl BarProgram {
    /// Parses and checks `source` (the declarations of a Feature and one expression) as
    /// [`Program::compile_shared`] does, for a series of bars.
    pub fn compile(
        source: &str,
        values: &[(&str, ParamValue)],
    ) -> Result<BarProgram, Vec<Diagnostic>> {
        let how = How {
            shared: true,
            position: None,
            key_root: false,
            inputs: Inputs::Bars,
        };
        Program::compile_parts(source, Mode::Feature, values, &how, (&[], &[])).map(
            |(program, deepest)| {
                BarProgram(
                    std::sync::Arc::new(program),
                    std::sync::Arc::default(),
                    std::sync::Arc::default(),
                    deepest,
                )
            },
        )
    }

    /// [`BarProgram::compile`] of `header` (the declarations) and the expression `text`, in
    /// which the identifiers at `refs` (the range of each in `text`, in characters, and
    /// which of `parts` it names) stand for programs compiled so before: the program is the
    /// one of `text` with each part's expression written out in parentheses where it is
    /// named, without reading that text again. `header` declares what the parts read too.
    pub fn compile_naming(
        header: &str,
        text: &str,
        refs: &[(usize, usize, usize)],
        parts: &[&BarProgram],
    ) -> Result<BarProgram, Vec<Diagnostic>> {
        let source = format!("{header}\n{text}");
        let base = header.chars().count() + 1;
        let refs: Vec<(Span, usize)> = refs
            .iter()
            .map(|(start, end, which)| (Span::new(base + start, base + end), *which))
            .collect();
        let parts: Vec<Part<'_>> = parts
            .iter()
            .map(|part| (&part.0.source.ast, part.3))
            .collect();
        let how = How {
            shared: true,
            position: None,
            key_root: false,
            inputs: Inputs::Bars,
        };
        Program::compile_parts(&source, Mode::Feature, &[], &how, (&refs, &parts)).map(
            |(program, deepest)| {
                BarProgram(
                    std::sync::Arc::new(program),
                    std::sync::Arc::default(),
                    std::sync::Arc::default(),
                    deepest,
                )
            },
        )
    }

    pub fn output_type(&self) -> &Type {
        self.0.output_type()
    }

    /// Whether `other` is this program itself (a clone of it), not only one of the same
    /// source: its clones share it.
    pub fn is_shared_with(&self, other: &BarProgram) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn canonical(&self) -> &str {
        self.0.canonical()
    }

    pub fn digest(&self) -> &str {
        self.0.digest()
    }

    /// About how many bytes the program holds (its clones share them): the tree's nodes,
    /// what the check found of each node, and its canonical text. The texts inside the
    /// nodes (names) are not counted; measured on real rules (2026-12-08) the three counted
    /// here were 98% of a program.
    pub fn held_bytes(&self) -> usize {
        use std::mem::size_of;
        let program = &*self.0;
        size_of::<Program>()
            + program.source.ast.nodes.len() * size_of::<crate::syntax::Node>()
            + program.types.len() * size_of::<Type>()
            + program.statics.len() * size_of::<Option<f64>>()
            + program.positional.len()
            + program.canonical.len()
            + program.digest.len()
    }
}

impl Program {
    /// What its primary import restricts the population to ([`Restriction::ALL`] without
    /// the `markets` / `price` clauses or a primary).
    pub fn restriction(&self) -> crate::population::Restriction {
        self.source
            .decls
            .iter()
            .find(|d| d.primary)
            .map_or(crate::population::Restriction::ALL, |d| d.restriction)
    }

    /// Parses and checks `source`. `values` overrides declared defaults; it must name only
    /// declared parameters and match their types exactly (an `Int` value is accepted for a
    /// `Number` parameter).
    pub fn compile(
        source: &str,
        mode: Mode,
        values: &[(&str, ParamValue)],
    ) -> Result<Program, Vec<Diagnostic>> {
        Program::compile_declared(source, mode, values, false, None, false, Inputs::Daily)
    }

    /// [`Program::compile`] for one root of declarations shared by several roots (the
    /// Strategy roles): a parameter or import this root does not use is not an error here;
    /// the caller checks that every declaration is used by some root.
    pub fn compile_shared(
        source: &str,
        mode: Mode,
        values: &[(&str, ParamValue)],
    ) -> Result<Program, Vec<Diagnostic>> {
        Program::compile_declared(source, mode, values, true, None, false, Inputs::Daily)
    }

    /// [`Program::compile_shared`] of an expression of a QQL search, which alone may read
    /// USD/JPY at the day's two instants (`fx_session`): a value made of the 1-minute bars
    /// stays where the Service keeps those bars (docs/spec/qql.md §2.9).
    pub fn compile_query(source: &str) -> Result<Program, Vec<Diagnostic>> {
        Program::compile_declared(
            source,
            Mode::Feature,
            &[],
            true,
            None,
            false,
            Inputs::DailyWithFx,
        )
    }

    /// [`Program::compile_shared`] of a Feature whose output may also be a group key (a
    /// `sector33` input, [`Kind::Key`]): its values index the evaluation's keys
    /// ([`crate::Evaluation::keys`]). QQL groups rows by it. It is an expression of a search, so the
    /// search's `fx_session` input may be declared beside it ([`Program::compile_query`]).
    pub fn compile_group_key(source: &str) -> Result<Program, Vec<Diagnostic>> {
        Program::compile_declared(
            source,
            Mode::Feature,
            &[],
            true,
            None,
            true,
            Inputs::DailyWithFx,
        )
    }

    /// [`Program::compile_shared`] of a Strategy role that may read the held position
    /// (`position.*`, [`PositionField`]) in pointwise operations.
    pub fn compile_position(
        source: &str,
        values: &[(&str, ParamValue)],
        position: &PositionTypes,
    ) -> Result<Program, Vec<Diagnostic>> {
        Program::compile_declared(
            source,
            Mode::Strategy,
            values,
            true,
            Some(position),
            false,
            Inputs::Daily,
        )
    }

    /// What an expression over a series of bars may not have: an input that is not the
    /// series, or a function that reads other instruments or the instrument's name.
    fn bars_refusal(parsed: &Source) -> Option<Diagnostic> {
        if let Some(decl) = parsed
            .decls
            .iter()
            .find(|d| d.interface != Interface::FxBar)
        {
            return Some(Diagnostic::new(
                "DSL_FX_UNSUPPORTED",
                format!(
                    "FXの足の式が読める入力は `fx_bar` だけです（`{}` は `{}`）",
                    decl.alias,
                    decl.interface.interface_id()
                ),
                decl.span,
            ));
        }
        if !parsed.decls.iter().any(|d| d.primary) {
            return Some(Diagnostic::new(
                "DSL_PRIMARY_REQUIRED",
                "`input primary m: fx_bar` が必要です",
                Span::default(),
            ));
        }
        // The other inputs are longer frames of the same pair or the bars of a pair, named by
        // their alias.
        if let Some(decl) = parsed.decls.iter().find(|d| {
            !d.primary
                && qrp_data::FxFrame::from_name(&d.alias).is_none()
                && qrp_data::fx_pair_of_input(&d.alias).is_none()
        }) {
            return Some(Diagnostic::new(
                "DSL_FX_UNSUPPORTED",
                format!(
                    "FXの足の式で主の入力のほかに読めるのは、時間足の名前（m5・m15・h1・h4・d1）か通貨ペアの名前（eurusd など）を付けた `fx_bar` だけです（`{}`）",
                    decl.alias
                ),
                decl.span,
            ));
        }
        parsed.ast.nodes.iter().find_map(|node| match node.kind {
            NodeKind::Call(function, _)
                if function.is_cross_sectional() || function == Function::Random =>
            {
                Some(Diagnostic::new(
                    "DSL_FX_UNSUPPORTED",
                    "FXの足の式では、銘柄をまたぐ関数（rank・top_n・sum など）と random は使えません（1つの通貨ペアの足の列を評価します）",
                    node.span,
                ))
            }
            _ => None,
        })
    }

    fn compile_declared(
        source: &str,
        mode: Mode,
        values_in: &[(&str, ParamValue)],
        shared: bool,
        position: Option<&PositionTypes>,
        key_root: bool,
        inputs: Inputs,
    ) -> Result<Program, Vec<Diagnostic>> {
        let how = How {
            shared,
            position,
            key_root,
            inputs,
        };
        Program::compile_parts(source, mode, values_in, &how, (&[], &[]))
            .map(|(program, _)| program)
    }

    /// [`Program::compile_declared`] with the parts named in the expression
    /// ([`parse_source_bound`]); also how deep the groups of the expression nest.
    fn compile_parts(
        source: &str,
        mode: Mode,
        values_in: &[(&str, ParamValue)],
        how: &How<'_>,
        (refs, parts): (&[(Span, usize)], &[Part<'_>]),
    ) -> Result<(Program, usize), Vec<Diagnostic>> {
        let How {
            shared,
            position,
            key_root,
            inputs,
        } = *how;
        let bars = inputs == Inputs::Bars;
        // The `universe <condition>` lines of a Strategy's declarations are its dynamic
        // population (docs/spec/dsl.md §5): taken out here, judged as programs of their own.
        let (blanked, terms) = if mode == Mode::Strategy {
            take_universe_terms(source)
        } else {
            (source.to_owned(), Vec::new())
        };
        let source = blanked.as_str();
        let (parsed, deepest) =
            parse_source_bound(source, mode, refs, parts).map_err(|d| vec![d])?;
        // The bars of a currency pair are read only by an expression compiled for a series of
        // bars ([`BarProgram`]): the evaluation over instruments and market days has no such
        // input.
        if !bars
            && let Some(decl) = parsed
                .decls
                .iter()
                .find(|d| d.interface == Interface::FxBar)
        {
            return Err(vec![Diagnostic::new(
                "DSL_FX_BAR_ELSEWHERE",
                "`fx_bar` の入力は、FXの足の式（QQLの fx_search）でだけ使えます",
                decl.span,
            )]);
        }
        // The swing points are worked out over a whole series of bars at once: the
        // evaluation over market days carries no state for them.
        if !bars
            && let Some(node) = parsed.ast.nodes.iter().find(
                |node| matches!(node.kind, NodeKind::Call(function, _) if function.is_swing()),
            )
        {
            return Err(vec![Diagnostic::new(
                "DSL_SWING_ELSEWHERE",
                "`swing_*` の関数は、FXの足の式（QQLの fx_search・fx_trial）でだけ使えます",
                node.span,
            )]);
        }
        if !bars
            && let Some(node) = parsed.ast.nodes.iter().find(
                |node| matches!(node.kind, NodeKind::Call(function, _) if function.is_supertrend()),
            )
        {
            return Err(vec![Diagnostic::new(
                "DSL_SUPERTREND_ELSEWHERE",
                "`supertrend_*` の関数は、FXの足の式（QQLの fx_search・fx_trial）でだけ使えます",
                node.span,
            )]);
        }
        if !bars
            && let Some(node) =
                parsed.ast.nodes.iter().find(
                    |node| matches!(node.kind, NodeKind::Call(function, _) if function.is_knn()),
                )
        {
            return Err(vec![Diagnostic::new(
                "DSL_KNN_ELSEWHERE",
                "`knn_*` の関数は、FXの足の式（QQLの fx_search・fx_trial）でだけ使えます",
                node.span,
            )]);
        }
        if inputs != Inputs::DailyWithFx
            && let Some(decl) = parsed
                .decls
                .iter()
                .find(|d| d.interface == Interface::FxSession)
        {
            return Err(vec![Diagnostic::new(
                "DSL_FX_SESSION_ELSEWHERE",
                "`fx_session` の入力は、QQLの search の式（let・where・group_by）でだけ使えます",
                decl.span,
            )]);
        }
        // A value carried from bar to bar is worked out over a whole series of bars: the
        // evaluation over market days stores no state for it.
        if !bars && let Some(row) = parsed.carries.first() {
            return Err(vec![Diagnostic::new(
                "DSL_CARRY_ELSEWHERE",
                "`carry` の行は、FXの足の式でだけ書けます",
                row.span,
            )]);
        }
        if bars && let Some(refusal) = Program::bars_refusal(&parsed) {
            return Err(vec![refusal]);
        }
        // A Feature is computed on every market (feature.md); only a QQL query's `inputs`
        // (shared declarations) restrict the population.
        if let (Mode::Feature, false, Some(decl)) = (
            mode,
            shared,
            parsed.decls.iter().find(|d| !d.restriction.is_all()),
        ) {
            return Err(vec![Diagnostic::new(
                "DSL_RESTRICTION_IN_FEATURE",
                "Featureは全市場・全価格の銘柄で計算します（`markets`・`sectors`・`scales`・`price` はStrategyのimportとQQLのinputsにだけ書けます）",
                decl.span,
            )]);
        }
        let values = bind(&parsed, values_in, shared).map_err(|d| vec![d])?;
        // The rules of a trial over bars are written with every variable written out where it
        // is read, so the same expression is there many times over: each is checked, printed
        // and planned once (`Ast::shared`). What is wrong is told of the expression as
        // written, every place of it: checked again as it is.
        let lean = bars.then(|| {
            let places: Vec<NodeId> = parsed
                .carries
                .iter()
                .flat_map(|row| [row.root, row.from])
                .collect();
            let (ast, places) = parsed.ast.shared_with(&places);
            let carries = parsed
                .carries
                .iter()
                .zip(places.chunks(2))
                .map(|(row, at)| crate::syntax::CarryRow {
                    root: at[0],
                    from: at[1],
                    ..row.clone()
                })
                .collect();
            Source {
                mode: parsed.mode,
                params: parsed.params.clone(),
                decls: parsed.decls.clone(),
                carries,
                ast,
            }
        });
        let (parsed, checker) = match lean {
            Some(lean) => {
                let checker = Checker::checked(&lean, &values, shared, position, key_root);
                if checker.diagnostics.is_empty() {
                    let found = (checker.positional, checker.types, checker.statics);
                    (lean, Ok(found))
                } else {
                    (parsed, Err(()))
                }
            }
            None => (parsed, Err(())),
        };
        let (positional, types, statics) = match checker {
            Ok(found) => found,
            Err(()) => {
                let checker = Checker::checked(&parsed, &values, shared, position, key_root);
                if !checker.diagnostics.is_empty() {
                    return Err(checker.diagnostics);
                }
                (checker.positional, checker.types, checker.statics)
            }
        };
        let canonical = canonical::canonical_text(&parsed);
        let digest = canonical::digest(&canonical);
        let program = Program {
            positional,
            types,
            statics,
            source: parsed,
            values,
            canonical,
            digest,
            instrument_root: None,
            population: None,
        };
        if terms.is_empty() {
            return Ok((program, deepest));
        }
        let (stage1, stage2) = compile_population(source, mode, values_in, &terms)?;
        Ok((program.with_population(stage1, stage2), deepest))
    }

    /// What the program reads of the data: the fields of each interface it names (`value` for a
    /// bare sector alias, `rate` for a bare USD/JPY alias), and the clauses of its primary
    /// import and of its dynamic population (`universe(…)`), which read the classification
    /// and the traded close. A static fact of the text: it depends on no data.
    pub fn reads(&self) -> Reads {
        let mut reads = Reads::default();
        self.collect_reads(&mut reads);
        reads
    }

    fn collect_reads(&self, reads: &mut Reads) {
        let interface_of = |alias: &str| {
            self.source
                .decls
                .iter()
                .find(|d| d.alias == alias)
                .map(|d| d.interface)
        };
        for node in &self.source.ast.nodes {
            if let NodeKind::Field { alias, field } = &node.kind
                && let Some(interface) = interface_of(alias)
            {
                let field = field.clone().unwrap_or_else(|| match interface {
                    Interface::Sector33 => "value".to_owned(),
                    Interface::UsdJpy => "rate".to_owned(),
                    // A declared series' fields are not names of the program's own: what a
                    // Strategy needs of one is told by its import lines ([`Program::alt_reads`]).
                    Interface::EquityBar
                    | Interface::FxBar
                    | Interface::FxSession
                    | Interface::Alt => String::new(),
                });
                if !field.is_empty() {
                    reads.fields.insert((interface.interface_id(), field));
                }
            }
        }
        let restriction = self.restriction();
        reads.markets |= restriction.markets != crate::population::MarketSet::ALL;
        reads.sectors |= restriction.sectors != crate::population::SectorSet::ALL;
        reads.scales |= restriction.scales != crate::population::ScaleSet::ALL;
        reads.price_band |= !restriction.band.is_none();
        if let Some(population) = &self.population {
            for stage in [&population.stage1, &population.stage2]
                .into_iter()
                .flatten()
            {
                stage.collect_reads(reads);
            }
        }
    }

    /// Whether the expression calls a cross-sectional function (`rank`, `top_n`, `sum`, …,
    /// and their `group_*`): its value at an instrument depends on the other instruments.
    pub fn reads_cross_section(&self) -> bool {
        self.source
            .ast
            .nodes
            .iter()
            .any(|n| matches!(&n.kind, NodeKind::Call(f, _) if f.is_cross_sectional()))
    }

    /// The program judged over the dynamic population `stage1` and `stage2` (Condition
    /// programs of the same declarations, instrument output; `stage1` reads no
    /// cross-sectional function and `stage2` is counted over the instruments that pass
    /// `stage1`). Its canonical form, digest and plan carry them, so a population is another
    /// computation. `None` and `None` returns the program as it is.
    pub fn with_population(mut self, stage1: Option<Program>, stage2: Option<Program>) -> Program {
        if stage1.is_none() && stage2.is_none() {
            return self;
        }
        self.population = Some(std::sync::Arc::new(Population { stage1, stage2 }));
        self.seal();
        self
    }

    /// The program judged over the dynamic population `reference` is (none when it has none): a
    /// price or any other expression evaluated beside the Strategy's roles, which must share
    /// their population (one evaluation has one).
    pub fn with_population_of(mut self, reference: &Program) -> Program {
        if reference.population.is_some() {
            self.population = reference.population.clone();
            self.seal();
        }
        self
    }

    /// The programs of the dynamic population's stages (none without one).
    pub fn population_programs(&self) -> impl Iterator<Item = &Program> {
        self.population
            .iter()
            .flat_map(|p| p.stage1.iter().chain(p.stage2.iter()))
    }

    /// The identity of the dynamic population (the stages' digests), `None` without one.
    pub fn population_digest(&self) -> Option<String> {
        let population = self.population.as_ref()?;
        let stage = |p: &Option<Program>| p.as_ref().map_or("-", Program::digest).to_owned();
        Some(format!(
            "{}+{}",
            stage(&population.stage1),
            stage(&population.stage2)
        ))
    }

    /// The canonical form and digest from the source (and the dynamic population).
    fn seal(&mut self) {
        self.canonical = canonical::canonical_text(&self.source);
        if let Some(digest) = self.population_digest() {
            self.canonical.push_str(&format!("\n# universe {digest}"));
        }
        if self.instrument_root.is_some() {
            self.canonical.push_str("\n# per instrument");
        }
        self.digest = canonical::digest(&self.canonical);
    }

    /// The program whose group value (a `Group` scope root) is read by each instrument, by
    /// the instrument's key of the group's `sector33` input, as a binary operation reads
    /// it: an instrument whose key is unknown is unknown for the key's reason. Any other
    /// program is returned as it is.
    pub fn broadcast_to_instruments(mut self) -> Program {
        let ty = self.output_type();
        if matches!(ty.scope, Some(Scope::Group(_))) {
            self.instrument_root = Some(Type {
                scope: Some(Scope::Instrument),
                kind: ty.kind.clone(),
            });
            self.seal();
        }
        self
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    /// The same program with node `node` of `source().ast` as its root.
    pub(crate) fn rooted_at(&self, node: NodeId) -> Program {
        let mut program = self.clone();
        program.source.ast.root = node;
        program.instrument_root = None;
        program.seal();
        program
    }

    pub fn mode(&self) -> Mode {
        self.source.mode
    }

    pub fn parameters(&self) -> &[ParamDecl] {
        &self.source.params
    }

    /// The bound value of a declared parameter.
    pub fn parameter_value(&self, name: &str) -> Option<ParamValue> {
        self.values.get(name).copied()
    }

    pub fn output_type(&self) -> &Type {
        self.instrument_root
            .as_ref()
            .unwrap_or(&self.types[self.source.ast.root])
    }

    /// The type of one node of `source().ast`.
    pub fn node_type(&self, node: NodeId) -> &Type {
        &self.types[node]
    }

    /// Whether node `node` of `source().ast` reads the held position (a `position.*` field
    /// at or below it).
    pub fn is_positional(&self, node: NodeId) -> bool {
        self.positional[node]
    }

    /// The value of a node computed from literals and parameters alone.
    pub fn constant(&self, node: NodeId) -> Option<f64> {
        self.static_value(node)
    }

    /// The canonical form: declarations and the expression with every argument explicit.
    pub fn canonical(&self) -> &str {
        &self.canonical
    }

    /// SHA-256 (hex) of [`Program::canonical`]; parameter values do not change it.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// `DSL_ADJUSTED_SCALE_OUTPUT` when the output unit is a split-adjusted level. Applied
    /// when a Feature is saved and to Strategy roles, not to Preview.
    pub fn adjusted_scale_output(&self) -> Option<Diagnostic> {
        let root = self.source.ast.root;
        self.types[root]
            .unit()
            .is_some_and(Unit::is_adjusted)
            .then(|| {
                Diagnostic::new(
                    "DSL_ADJUSTED_SCALE_OUTPUT",
                    "分割調整した値（adj_*）は水準に意味がありません。終値で割って比率にしてください（例: ema(c.adj_close, 20, start=\"2025-01-06\") / c.adj_close）。株価の水準なら c.close を使います",
                    self.source.ast.nodes[root].span,
                )
            })
    }

    /// The bound integer of a literal or parameter node.
    pub(crate) fn int_value(&self, node: NodeId) -> Option<i64> {
        match &self.source.ast.nodes[node].kind {
            NodeKind::Literal(Literal::Int(v)) => Some(*v),
            NodeKind::Param(name) => match self.values[name] {
                ParamValue::Int(v) => Some(v),
                _ => None,
            },
            _ => None,
        }
    }

    pub(crate) fn static_value(&self, node: NodeId) -> Option<f64> {
        self.statics[node]
    }

    pub(crate) fn decl(&self, alias: &str) -> Option<usize> {
        self.source.decls.iter().position(|d| d.alias == alias)
    }
}

fn bind(
    source: &Source,
    supplied: &[(&str, ParamValue)],
    shared: bool,
) -> Result<BTreeMap<String, ParamValue>, Diagnostic> {
    let nowhere = Span::default();
    for (name, _) in supplied {
        if !source.params.iter().any(|p| p.name == *name) {
            return Err(Diagnostic::new(
                "DSL_UNDECLARED_PARAMETER",
                format!("parameter `${name}` は宣言されていません"),
                nowhere,
            ));
        }
    }
    let used: BTreeSet<&str> = source
        .ast
        .nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Param(name) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    if let Some(unused) = source
        .params
        .iter()
        .find(|p| !shared && !used.contains(p.name.as_str()))
    {
        return Err(Diagnostic::new(
            "DSL_UNUSED_PARAMETER",
            format!("parameter `${}` が式で使われていません", unused.name),
            unused.span,
        ));
    }
    let mut bound = BTreeMap::new();
    for decl in &source.params {
        let value = supplied
            .iter()
            .find(|(name, _)| *name == decl.name)
            .map_or(decl.default, |(_, v)| *v);
        let value = match (decl.default.kind(), value) {
            (ParamKind::Number, ParamValue::Int(v)) => ParamValue::Number(v as f64),
            (kind, value) if kind == value.kind() => value,
            (kind, _) => {
                return Err(Diagnostic::new(
                    "DSL_PARAMETER_TYPE",
                    format!("`${}` には{kind:?}の値が必要です", decl.name),
                    decl.span,
                ));
            }
        };
        if matches!(value, ParamValue::Number(v) if !v.is_finite()) {
            return Err(Diagnostic::new(
                "DSL_PARAMETER_NONFINITE",
                format!("`${}` の値は有限でなければなりません", decl.name),
                decl.span,
            ));
        }
        bound.insert(decl.name.clone(), value);
    }
    Ok(bound)
}

struct Checker<'a> {
    source: &'a Source,
    values: &'a BTreeMap<String, ParamValue>,
    types: Vec<Type>,
    statics: Vec<Option<f64>>,
    used_aliases: BTreeSet<String>,
    start_args: BTreeSet<NodeId>,
    diagnostics: Vec<Diagnostic>,
    shared: bool,
    position: Option<&'a PositionTypes>,
    positional: Vec<bool>,
    /// The nodes that read a `carry` row whose first value is a constant: they take the unit
    /// of what they are combined with, as a constant does ([`Checker::promote`]).
    flexible: BTreeSet<NodeId>,
    /// The kinds of the rows as a first reading found them ([`Checker::checked`]); none in
    /// that first reading.
    rows: Vec<Type>,
    /// Whether the output may be a group key ([`Program::compile_group_key`]).
    key_root: bool,
}

fn number(unit: Unit, scope: Option<Scope>) -> Type {
    Type {
        scope,
        kind: Kind::Number(unit),
    }
}

/// `ty` as a series over the bars (a constant's kind, read bar by bar).
fn series(ty: Type) -> Type {
    Type {
        scope: ty.scope.or(Some(Scope::Instrument)),
        ..ty
    }
}

fn condition(scope: Option<Scope>) -> Type {
    Type {
        scope,
        kind: Kind::Condition,
    }
}

impl<'a> Checker<'a> {
    fn new(
        source: &'a Source,
        values: &'a BTreeMap<String, ParamValue>,
        shared: bool,
        position: Option<&'a PositionTypes>,
    ) -> Checker<'a> {
        Checker {
            position,
            positional: Vec::with_capacity(source.ast.nodes.len()),
            source,
            values,
            types: Vec::with_capacity(source.ast.nodes.len()),
            statics: Vec::with_capacity(source.ast.nodes.len()),
            used_aliases: BTreeSet::new(),
            start_args: BTreeSet::new(),
            diagnostics: Vec::new(),
            shared,
            flexible: BTreeSet::new(),
            rows: Vec::new(),
            key_root: false,
        }
    }

    /// The source checked. Where a row is from a constant, its kind is not known before
    /// the row is read (the row may read itself), so the source is read twice: the second
    /// time every `prev` has the kind the first reading found for its row.
    fn checked(
        source: &'a Source,
        values: &'a BTreeMap<String, ParamValue>,
        shared: bool,
        position: Option<&'a PositionTypes>,
        key_root: bool,
    ) -> Checker<'a> {
        let mut checker = Checker::new(source, values, shared, position);
        checker.key_root = key_root;
        checker.run();
        if checker.flexible.is_empty() {
            return checker;
        }
        let rows = source
            .carries
            .iter()
            .map(|row| checker.types[row.root].clone())
            .collect();
        let mut again = Checker::new(source, values, shared, position);
        again.key_root = key_root;
        again.rows = rows;
        again.run();
        again
    }

    fn error(&mut self, code: &'static str, message: impl Into<String>, node: NodeId) {
        let span = self.source.ast.nodes[node].span;
        self.diagnostics.push(Diagnostic::new(code, message, span));
    }

    fn run(&mut self) {
        let ast = &self.source.ast;
        for id in 0..ast.nodes.len() {
            let children: Vec<NodeId> = match &ast.nodes[id].kind {
                NodeKind::Unary(_, x) => vec![*x],
                NodeKind::Binary(_, a, b) => vec![*a, *b],
                NodeKind::Call(_, args) => args.iter().flatten().copied().collect(),
                _ => Vec::new(),
            };
            let positional = matches!(&ast.nodes[id].kind, NodeKind::Field { alias, .. } if alias == POSITION)
                || children.iter().any(|c| self.positional[*c]);
            self.positional.push(positional);
            let (ty, value) = match &ast.nodes[id].kind {
                NodeKind::Call(function, _) if positional && !function.is_pointwise() => {
                    self.error(
                        "DSL_POSITION_TIME_OPERATOR",
                        format!(
                            "`position` の値は点ごとの演算（四則・比較・& | !・abs・clip等）にだけ使えます。`{}` には使えません",
                            function.name()
                        ),
                        id,
                    );
                    (Type::unknown(), None)
                }
                _ => self.check_node(id),
            };
            self.types.push(ty);
            self.statics.push(value);
        }
        for (id, node) in ast.nodes.iter().enumerate() {
            if matches!(node.kind, NodeKind::Timestamp(_) | NodeKind::FirstDay)
                && !self.start_args.contains(&id)
            {
                self.error(
                    "DSL_INVALID_START",
                    "日時literalと `first` は `start` 引数にだけ書けます",
                    id,
                );
            }
        }
        self.check_carries();
        let root = ast.root;
        let root_type = &self.types[root];
        let key = self.key_root && root_type.kind == Kind::Key;
        if !(key
            || matches!(
                root_type.kind,
                Kind::Number(_) | Kind::Condition | Kind::Unknown
            ))
            || (root_type.scope.is_none() && root_type.kind != Kind::Unknown)
        {
            let message = format!("式の出力は数値またはConditionの系列です（{root_type}）");
            self.error("DSL_TYPE_MISMATCH", message, root);
        }
        for decl in &self.source.decls {
            if !self.shared && !self.used_aliases.contains(&decl.alias) {
                self.diagnostics.push(Diagnostic::new(
                    "DSL_UNUSED_IMPORT",
                    format!("`{}` は式で使われていません", decl.alias),
                    decl.span,
                ));
            }
        }
        let primary = self.source.decls.iter().find(|d| d.primary);
        // A market value without a primary: an aggregation, or the market's own input.
        let aggregated = ast
            .nodes
            .iter()
            .any(|n| matches!(n.kind, NodeKind::Call(f, _) if f.is_aggregate()))
            || self
                .source
                .decls
                .iter()
                .any(|d| matches!(d.interface, Interface::UsdJpy | Interface::FxSession));
        let required = match self.source.mode {
            Mode::Feature => primary.is_none() && !aggregated,
            Mode::Strategy => primary.is_none_or(|d| d.interface != Interface::EquityBar),
        };
        if required {
            self.diagnostics.push(Diagnostic::new(
                "DSL_PRIMARY_REQUIRED",
                match self.source.mode {
                    Mode::Feature => {
                        "primaryの入力が必要です（市場・業種の集約と為替だけの式を除く）"
                    }
                    Mode::Strategy => "`import primary jquants.equity.daily as ...` が必要です",
                },
                Span::default(),
            ));
        }
    }

    fn param_value(&self, name: &str) -> ParamValue {
        self.values[name]
    }

    fn check_node(&mut self, id: NodeId) -> (Type, Option<f64>) {
        let node = &self.source.ast.nodes[id];
        match &node.kind {
            NodeKind::Literal(literal) => literal_type(*literal),
            NodeKind::Param(name) => literal_type(match self.param_value(name) {
                ParamValue::Int(v) => Literal::Int(v),
                ParamValue::Number(v) => Literal::Number(v),
                ParamValue::Bool(v) => Literal::Bool(v),
            }),
            NodeKind::Timestamp(_) | NodeKind::FirstDay => (Type::scalar(Kind::Timestamp), None),
            NodeKind::Field { alias, field } => (self.field(id, alias, field.as_deref()), None),
            // A row read a bar before has the kind of what it is from (read before every
            // row): a constant there leaves the unit to what the value is combined with.
            NodeKind::Prev { row, .. } => {
                let from = self.source.carries[*row].from;
                match self.rows.get(*row) {
                    Some(found) if self.statics[from].is_some() => (series(found.clone()), None),
                    _ => {
                        if self.statics[from].is_some() {
                            self.flexible.insert(id);
                        }
                        (series(self.types[from].clone()), None)
                    }
                }
            }
            // A row read at its bar (a row above, or by the expression) has its kind.
            NodeKind::Carried(row) => {
                let root = self.source.carries[*row].root;
                (series(self.types[root].clone()), None)
            }
            NodeKind::Unary(op, operand) => self.unary(id, *op, *operand),
            NodeKind::Binary(op, left, right) => self.binary(id, *op, *left, *right),
            NodeKind::Call(function, args) if function.binary_op().is_some() => {
                let op = function.binary_op().unwrap();
                self.binary(id, op, args[0].expect("a"), args[1].expect("b"))
            }
            NodeKind::Call(function, args) => (self.call(id, *function, args), None),
        }
    }

    fn field(&mut self, id: NodeId, alias: &str, field: Option<&str>) -> Type {
        if alias == POSITION {
            return self.position_field(id, field);
        }
        let Some(decl) = self.source.decls.iter().find(|d| d.alias == alias) else {
            self.error(
                "DSL_UNKNOWN_NAME",
                format!("`{alias}` は宣言されていません"),
                id,
            );
            return Type::unknown();
        };
        self.used_aliases.insert(alias.to_owned());
        let instrument = Some(Scope::Instrument);
        match decl.interface {
            Interface::EquityBar => {
                let Some(field) = field else {
                    self.error(
                        "DSL_BARE_RECORD_ASSET",
                        format!("`{alias}` はfieldを指定して `{alias}.close` のように参照します"),
                        id,
                    );
                    return Type::unknown();
                };
                let Some(class) = EQUITY_BAR_FIELDS
                    .iter()
                    .find_map(|(name, class)| (*name == field).then_some(*class))
                else {
                    let names: Vec<&'static str> =
                        EQUITY_BAR_FIELDS.iter().map(|(name, _)| *name).collect();
                    let near = crate::syntax::nearest_names(field, &names);
                    let near = if near.is_empty() {
                        String::new()
                    } else {
                        format!("{}{}", crate::diagnostic::NEAR_NAMES, near.join("、"))
                    };
                    self.error(
                        "DSL_UNKNOWN_ASSET_FIELD",
                        format!(
                            "`{alias}` にfield `{field}` はありません{near}{}{}）",
                            crate::diagnostic::KNOWN_FIELDS,
                            names.join("、")
                        ),
                        id,
                    );
                    return Type::unknown();
                };
                let unit = match class {
                    FieldClass::Condition => return condition(instrument),
                    FieldClass::Price => Unit::base(Base::Price),
                    FieldClass::Volume => Unit::base(Base::Volume),
                    FieldClass::AdjustedPrice => Unit::base(Base::AdjustedPrice),
                    FieldClass::AdjustedVolume => Unit::base(Base::AdjustedVolume),
                    // Yen amounts: the same unit as `close * volume`.
                    FieldClass::Amount => {
                        Unit::base(Base::Price).combine(&Unit::base(Base::Volume), 1)
                    }
                    FieldClass::Ratio => Unit::ratio(),
                };
                number(unit, instrument)
            }
            Interface::FxBar => {
                let class = field.and_then(|field| {
                    FX_BAR_FIELDS
                        .iter()
                        .find_map(|(name, class)| (*name == field).then_some(*class))
                });
                match class {
                    Some(FxFieldClass::Price) => number(Unit::base(Base::FxPrice), instrument),
                    Some(FxFieldClass::Int) => number(Unit::Int, instrument),
                    Some(FxFieldClass::Condition) => condition(instrument),
                    Some(FxFieldClass::Rate | FxFieldClass::Swap | FxFieldClass::Contracts) => {
                        number(Unit::ratio(), instrument)
                    }
                    None => {
                        let names: Vec<&str> =
                            FX_BAR_FIELDS.iter().map(|(name, _)| *name).collect();
                        self.error(
                            "DSL_UNKNOWN_ASSET_FIELD",
                            format!(
                                "`{alias}` は `{alias}.close` のようにfieldを指定します（{}）",
                                names.join("、")
                            ),
                            id,
                        );
                        Type::unknown()
                    }
                }
            }
            Interface::FxSession => {
                if !matches!(field, Some("open" | "close")) {
                    self.error(
                        "DSL_UNKNOWN_ASSET_FIELD",
                        format!(
                            "`{alias}` のfieldは `open`（9:00の値）と `close`（東証の引けの時刻の値）です（`{alias}.close`）"
                        ),
                        id,
                    );
                    return Type::unknown();
                }
                number(Unit::base(Base::FxPrice), Some(Scope::Market))
            }
            Interface::UsdJpy => {
                if field != Some("rate") {
                    self.error(
                        "DSL_UNKNOWN_ASSET_FIELD",
                        format!("`{alias}` のfieldは `rate` だけです（`{alias}.rate`）"),
                        id,
                    );
                    return Type::unknown();
                }
                number(Unit::base(Base::JpyPerUsd), Some(Scope::Market))
            }
            Interface::Alt => {
                let Some(field) = field else {
                    self.error(
                        "DSL_BARE_RECORD_ASSET",
                        format!("`{alias}` はfieldを指定して `{alias}.<field>` のように参照します（field は relation の宣言の名前）"),
                        id,
                    );
                    return Type::unknown();
                };
                if field.is_empty() {
                    return Type::unknown();
                }
                // The unit the provider declared is not carried into the types (a field is
                // a plain number); whether the relation has the field is told when the
                // program is evaluated against a Data Plane. A series read by the code of
                // each instrument is a value of the instrument; the others are the market's.
                let each = decl.alt.as_ref().is_some_and(|alt| alt.by_jp_code);
                number(
                    Unit::ratio(),
                    Some(if each {
                        Scope::Instrument
                    } else {
                        Scope::Market
                    }),
                )
            }
            Interface::Sector33 => {
                if field.is_some_and(|f| f != "value") {
                    self.error(
                        "DSL_UNKNOWN_ASSET_FIELD",
                        format!("`{alias}` のfieldは `value` だけです"),
                        id,
                    );
                    return Type::unknown();
                }
                Type {
                    scope: instrument,
                    kind: Kind::Key,
                }
            }
        }
    }

    fn unary(&mut self, id: NodeId, op: UnaryOp, operand: NodeId) -> (Type, Option<f64>) {
        let ty = self.types[operand].clone();
        if ty.kind == Kind::Unknown {
            return (Type::unknown(), None);
        }
        match op {
            UnaryOp::Neg if ty.is_numeric() => {
                let value = self.statics[operand].map(|v| -v);
                (ty, value)
            }
            // A constant Condition (made of literals and parameters) is folded.
            UnaryOp::Not if ty.kind == Kind::Condition => {
                let value = self.statics[operand].map(|v| 1.0 - v);
                (ty, value)
            }
            UnaryOp::Neg => {
                self.error(
                    "DSL_TYPE_MISMATCH",
                    format!("単項 `-` には数値が必要です（{ty}）"),
                    id,
                );
                (Type::unknown(), None)
            }
            UnaryOp::Not => {
                self.error(
                    "DSL_TYPE_MISMATCH",
                    format!("`!` にはConditionが必要です（{ty}）"),
                    id,
                );
                (Type::unknown(), None)
            }
        }
    }

    /// Gives a static constant the unit of the other operand (literal promotion), and rejects
    /// a nonzero constant against a split-adjusted unit.
    fn promote(&mut self, a: NodeId, b: NodeId) {
        for (constant, other) in [(a, b), (b, a)] {
            if let Some(value) = self.statics[constant]
                && value != 0.0
                && self.types[other].unit().is_some_and(Unit::is_adjusted)
            {
                self.error(
                    "DSL_ADJUSTED_SCALE_LITERAL",
                    "分割調整した値（adj_*）は水準に意味がないため、比較・加減算できる定数は0だけです。終値で割った比率（例: c.adj_close / lag(c.adj_close, 1)）を定数と比べてください。株価の水準なら c.close を使います",
                    constant,
                );
            }
        }
        let free = |checker: &Self, id: NodeId| {
            checker.statics[id].is_some() || checker.flexible.contains(&id)
        };
        let (sa, sb) = (free(self, a), free(self, b));
        let (ua, ub) = (self.types[a].unit().cloned(), self.types[b].unit().cloned());
        let (Some(ua), Some(ub)) = (ua, ub) else {
            return;
        };
        // A constant becomes a scalar of the unit; a carried value keeps being a series.
        let take = |checker: &mut Self, id: NodeId, unit: Unit| {
            let scope = checker.types[id].scope.clone();
            checker.types[id] = number(unit, scope.filter(|_| checker.flexible.contains(&id)));
        };
        if sa && sb {
            if ua == Unit::Int && ub != Unit::Int {
                take(self, a, ub);
            } else if ub == Unit::Int && ua != Unit::Int {
                take(self, b, ua);
            }
        } else if sa && ub != Unit::Int {
            take(self, a, ub);
        } else if sb && ua != Unit::Int {
            take(self, b, ua);
        }
    }

    /// The `carry` rows, after every node is typed: a row and what it is from are of one
    /// kind (numbers of one unit, or Conditions), every reading of a row is of that kind,
    /// and what depends on a carried value inside a row is worked out from the values of
    /// the same bar alone (no function of earlier bars: the group is followed bar by bar,
    /// and such a function would need the bars it has not come to).
    fn check_carries(&mut self) {
        let source = self.source;
        let ast = &source.ast;
        if source.carries.is_empty() {
            return;
        }
        let kind_of = |ty: &Type| match &ty.kind {
            Kind::Condition => Some(None),
            Kind::Number(unit) => Some(Some(unit.clone())),
            _ => None,
        };
        for row in &source.carries {
            if matches!(self.types[row.root].kind, Kind::Unknown)
                || matches!(self.types[row.from].kind, Kind::Unknown)
            {
                continue;
            }
            self.promote(row.root, row.from);
            let (of_row, of_first) = (
                kind_of(&self.types[row.root]),
                kind_of(&self.types[row.from]),
            );
            if of_row.is_none() || of_row != of_first {
                let message = format!(
                    "`carry {}` の式と初めの式（`from` の後）は同じ種類・同じ単位にします（{} と {}）",
                    row.name, self.types[row.root], self.types[row.from]
                );
                self.diagnostics
                    .push(Diagnostic::new("DSL_CARRY_TYPE", message, row.span));
            }
        }
        for id in 0..ast.nodes.len() {
            let row = match ast.nodes[id].kind {
                NodeKind::Prev { row, .. } | NodeKind::Carried(row) => row,
                _ => continue,
            };
            let root = source.carries[row].root;
            let (read, written) = (kind_of(&self.types[id]), kind_of(&self.types[root]));
            if read.is_some() && written.is_some() && read != written {
                let message = format!(
                    "`{}` はここで {} として読まれていますが、行の式は {} です（初めの式を行の式と同じ単位で書きます。例: `from 0 * m.close`）",
                    source.carries[row].name, self.types[id], self.types[root]
                );
                self.error("DSL_CARRY_TYPE", message, id);
            }
        }
        // What depends on a carried value, and what the rows reach.
        let children = |id: NodeId| -> Vec<NodeId> {
            match &ast.nodes[id].kind {
                NodeKind::Unary(_, x) => vec![*x],
                NodeKind::Binary(_, a, b) => vec![*a, *b],
                NodeKind::Call(_, args) => args.iter().flatten().copied().collect(),
                _ => Vec::new(),
            }
        };
        let mut depends = vec![false; ast.nodes.len()];
        for id in 0..ast.nodes.len() {
            depends[id] = matches!(
                ast.nodes[id].kind,
                NodeKind::Prev { .. } | NodeKind::Carried(_)
            ) || children(id).iter().any(|c| depends[*c]);
        }
        let mut seen = vec![false; ast.nodes.len()];
        let mut left: Vec<NodeId> = source.carries.iter().map(|row| row.root).collect();
        while let Some(id) = left.pop() {
            if !depends[id] || std::mem::replace(&mut seen[id], true) {
                continue;
            }
            if let NodeKind::Call(function, _) = &ast.nodes[id].kind
                && !function.is_pointwise()
                && function.binary_op().is_none()
            {
                let message = format!(
                    "`carry` の行の中で、`prev` やほかの行の値に頼る計算は、同じ足の値だけの演算（四則・比較・& | !・if・max・min・abs・clip 等）にします。`{}` には渡せません（行の外の式では `{}(名前, …)` と書けます）",
                    function.name(),
                    function.name()
                );
                self.error("DSL_CARRY_HISTORY", message, id);
                continue;
            }
            left.extend(children(id));
        }
    }

    /// The scope of a value combining `a` and `b`. A market value is given to every
    /// instrument and group key, and a group value to each instrument of the group (by its
    /// key that day): the result has the finer scope.
    fn scope_of(&mut self, id: NodeId, a: &Type, b: &Type) -> Option<Option<Scope>> {
        match (&a.scope, &b.scope) {
            (None, s) | (s, None) => Some(s.clone()),
            (Some(x), Some(y)) if x == y => Some(Some(x.clone())),
            (Some(Scope::Instrument), Some(Scope::Market | Scope::Group(_)))
            | (Some(Scope::Market | Scope::Group(_)), Some(Scope::Instrument)) => {
                Some(Some(Scope::Instrument))
            }
            (Some(Scope::Market), Some(Scope::Group(alias)))
            | (Some(Scope::Group(alias)), Some(Scope::Market)) => {
                Some(Some(Scope::Group(alias.clone())))
            }
            (Some(x), Some(y)) => {
                self.error(
                    "DSL_SCOPE_MISMATCH",
                    format!("対象の違う系列は組み合わせられません（{x} と {y}）"),
                    id,
                );
                None
            }
        }
    }

    /// `position.<field>`: Instrument values of the held position, in a role that reads it.
    fn position_field(&mut self, id: NodeId, field: Option<&str>) -> Type {
        let Some(position) = self.position else {
            self.error(
                "DSL_POSITION_CONTEXT_ROLE",
                "`position`（保有の建値・保有日数など）はExitと1段目の売却条件（exit1）でだけ使えます",
                id,
            );
            return Type::unknown();
        };
        let Some(field) = field else {
            self.error(
                "DSL_BARE_RECORD_ASSET",
                "`position` はfieldを指定して `position.entry_price` のように参照します",
                id,
            );
            return Type::unknown();
        };
        let instrument = Some(Scope::Instrument);
        match PositionField::parse(field, position) {
            Some(PositionField::BarsHeld | PositionField::Lots | PositionField::Stage) => {
                number(Unit::Int, instrument)
            }
            Some(
                PositionField::EntryPrice
                | PositionField::FirstEntryPrice
                | PositionField::HighSinceEntry
                | PositionField::LowSinceEntry
                | PositionField::CloseHighSinceEntry,
            ) => number(Unit::base(Base::Price), instrument),
            Some(PositionField::Snapshot(k)) => Type {
                scope: instrument,
                ..position.snapshots[k].1.clone()
            },
            Some(PositionField::Track(k)) => Type {
                scope: instrument,
                ..position.tracks[k].1.clone()
            },
            None => {
                let message = match (field.strip_prefix("snap."), field.strip_prefix("track.")) {
                    (Some(name), _) => format!(
                        "snapshot `{name}` は宣言されていません（共有宣言に `snapshot {name} = 式` を書きます）"
                    ),
                    (_, Some(name)) => format!(
                        "track `{name}` は宣言されていません（共有宣言に `track {name} = max(式)` か `track {name} = min(式)` を書きます。trackの式の中ではtrackを読めません）"
                    ),
                    _ => format!(
                        "`position` にfield `{field}` はありません（{}、snap.名前、track.名前）",
                        PositionField::NAMES.join("、")
                    ),
                };
                self.error("DSL_UNKNOWN_ASSET_FIELD", message, id);
                Type::unknown()
            }
        }
    }

    fn binary(&mut self, id: NodeId, op: BinaryOp, a: NodeId, b: NodeId) -> (Type, Option<f64>) {
        if self.types[a].kind == Kind::Unknown || self.types[b].kind == Kind::Unknown {
            return (Type::unknown(), None);
        }
        if matches!(op, BinaryOp::And | BinaryOp::Or) {
            let (ta, tb) = (self.types[a].clone(), self.types[b].clone());
            if ta.kind != Kind::Condition || tb.kind != Kind::Condition {
                self.error(
                    "DSL_TYPE_MISMATCH",
                    format!("`{}` にはConditionが必要です（{ta}, {tb}）", op.symbol()),
                    id,
                );
                return (Type::unknown(), None);
            }
            let value = match (self.statics[a], self.statics[b]) {
                (Some(x), Some(y)) => Some(f64::from(u8::from(if op == BinaryOp::And {
                    x != 0.0 && y != 0.0
                } else {
                    x != 0.0 || y != 0.0
                }))),
                _ => None,
            };
            return match self.scope_of(id, &ta, &tb) {
                Some(scope) => (condition(scope), value),
                None => (Type::unknown(), None),
            };
        }
        // A Condition times a number is the number where it holds and 0 where it does not
        // (a membership weight: `w * c.topix100`).
        let (ka, kb) = (&self.types[a].kind, &self.types[b].kind);
        if op == BinaryOp::Mul
            && (*ka == Kind::Condition && self.types[b].is_numeric()
                || *kb == Kind::Condition && self.types[a].is_numeric())
        {
            let (ta, tb) = (self.types[a].clone(), self.types[b].clone());
            let unit = ta.unit().or(tb.unit()).unwrap().clone();
            return match self.scope_of(id, &ta, &tb) {
                Some(scope) => (number(unit, scope), None),
                None => (Type::unknown(), None),
            };
        }
        if !self.types[a].is_numeric() || !self.types[b].is_numeric() {
            let message = format!(
                "`{}` には数値が必要です（{}, {}）",
                op.symbol(),
                self.types[a],
                self.types[b]
            );
            self.error("DSL_TYPE_MISMATCH", message, id);
            return (Type::unknown(), None);
        }
        let additive = matches!(
            op,
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Max | BinaryOp::Min
        ) || op.is_comparison();
        if additive {
            self.promote(a, b);
        }
        let (ta, tb) = (self.types[a].clone(), self.types[b].clone());
        let (ua, ub) = (ta.unit().unwrap().clone(), tb.unit().unwrap().clone());
        if additive && ua != ub {
            self.error(
                "DSL_UNIT_MISMATCH",
                format!(
                    "`{}` には同じ単位が必要です（{ua} と {ub}）。{}",
                    op.symbol(),
                    unit_fix(&ua, &ub)
                ),
                id,
            );
            return (Type::unknown(), None);
        }
        let Some(scope) = self.scope_of(id, &ta, &tb) else {
            return (Type::unknown(), None);
        };
        let (va, vb) = (self.statics[a], self.statics[b]);
        let value = match (va, vb) {
            (Some(x), Some(y)) => match op {
                BinaryOp::Add => Some(x + y),
                BinaryOp::Sub => Some(x - y),
                BinaryOp::Max => Some(x.max(y)),
                BinaryOp::Min => Some(x.min(y)),
                BinaryOp::Mul => Some(x * y),
                BinaryOp::Div if y != 0.0 => Some(x / y),
                // A comparison of constants is a constant Condition (so an `if` on a
                // parameter alone keeps one branch).
                BinaryOp::Lt => Some(f64::from(u8::from(x < y))),
                BinaryOp::Le => Some(f64::from(u8::from(x <= y))),
                BinaryOp::Gt => Some(f64::from(u8::from(x > y))),
                BinaryOp::Ge => Some(f64::from(u8::from(x >= y))),
                BinaryOp::Eq => Some(f64::from(u8::from(x == y))),
                BinaryOp::Ne => Some(f64::from(u8::from(x != y))),
                _ => None,
            },
            _ => None,
        };
        let value = match value {
            Some(v) if !v.is_finite() => {
                self.error(
                    "DSL_NONFINITE_CONSTANT",
                    "定数の計算結果が有限ではありません",
                    id,
                );
                None
            }
            other => other,
        };
        let ty = match op {
            _ if op.is_comparison() => condition(scope),
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Max | BinaryOp::Min => number(ua, scope),
            BinaryOp::Mul => number(ua.combine(&ub, 1), scope),
            _ => number(ua.combine(&ub, -1), scope),
        };
        (ty, value)
    }

    /// A nonnegative integer literal or parameter at least `minimum`.
    fn require_int(
        &mut self,
        node: Option<NodeId>,
        default: Option<i64>,
        minimum: i64,
        code: &'static str,
        call: NodeId,
    ) {
        let value = match node {
            None => default,
            Some(n) => match &self.source.ast.nodes[n].kind {
                NodeKind::Literal(Literal::Int(v)) => Some(*v),
                NodeKind::Param(name) => match self.param_value(name) {
                    ParamValue::Int(v) => Some(v),
                    _ => None,
                },
                _ => None,
            },
        };
        if value.is_none_or(|v| v < minimum) {
            self.error(code, format!("整数の定数で{minimum}以上を指定します"), call);
        }
    }

    /// `nth` of `value_when`: a whole number of 1 to [`MAX_NTH`].
    fn require_nth(&mut self, node: Option<NodeId>, call: NodeId) {
        let value = match node {
            None => Some(1),
            Some(n) => match &self.source.ast.nodes[n].kind {
                NodeKind::Literal(Literal::Int(v)) => Some(*v),
                NodeKind::Param(name) => match self.param_value(name) {
                    ParamValue::Int(v) => Some(v),
                    _ => None,
                },
                _ => None,
            },
        };
        if value.is_none_or(|v| !(1..=crate::functions::MAX_NTH).contains(&v)) {
            self.error(
                "DSL_INVALID_PARAMETER",
                format!(
                    "`nth`（`swing_*` では `n`）は1から{}の整数の定数で指定します（直近から数えて何番目か）",
                    crate::functions::MAX_NTH
                ),
                call,
            );
        }
    }

    /// `ddof` of `rolling_std`: the constant 0 (divide by the window) or 1 (by one less).
    fn require_ddof(&mut self, node: Option<NodeId>, call: NodeId) {
        let value = match node {
            None => Some(1),
            Some(n) => match &self.source.ast.nodes[n].kind {
                NodeKind::Literal(Literal::Int(v)) => Some(*v),
                NodeKind::Param(name) => match self.param_value(name) {
                    ParamValue::Int(v) => Some(v),
                    _ => None,
                },
                _ => None,
            },
        };
        if value.is_none_or(|v| !(0..=1).contains(&v)) {
            self.error(
                "DSL_INVALID_PARAMETER",
                "`ddof` は整数の定数 0 か 1 で指定します（1 は標本標準偏差で n − 1 で割る。0 は母標準偏差で n で割る。既定は 1）"
                    .to_owned(),
                call,
            );
        }
    }

    fn call(&mut self, id: NodeId, function: Function, args: &[Option<NodeId>]) -> Type {
        if function.is_prefix()
            && let Some(start) = args[function.start_index()]
        {
            self.start_args.insert(start);
        }
        if args
            .iter()
            .flatten()
            .any(|a| self.types[*a].kind == Kind::Unknown)
        {
            return Type::unknown();
        }
        if matches!(
            function,
            Function::Weekday | Function::WeekIndex | Function::MonthIndex
        ) {
            // The calendar's day, a market value without an argument.
            return number(Unit::Int, Some(Scope::Market));
        }
        let x = args[0].expect("first argument is required");
        let tx = self.types[x].clone();
        let params = function.params();
        let mismatch = |checker: &mut Checker<'_>, expected: &str| {
            let message = format!(
                "`{}` の `x` には{expected}が必要です（{tx}）",
                function.name()
            );
            checker.error("DSL_TYPE_MISMATCH", message, id);
            Type::unknown()
        };
        use Function as F;
        match function {
            F::Max | F::Min => unreachable!("checked as a binary operation"),
            F::Weekday | F::WeekIndex | F::MonthIndex => unreachable!("typed before"),
            F::If => {
                // `if(condition, then, else)`: the value of the branch the condition selects.
                // The branches have one type: numbers of one unit (a literal takes the other
                // branch's unit, as in `max`), or Conditions.
                let (a, b) = (args[1].expect("then"), args[2].expect("else"));
                if tx.kind != Kind::Condition {
                    let message = format!("`if` の `condition` にはConditionが必要です（{tx}）");
                    self.error("DSL_TYPE_MISMATCH", message, id);
                    return Type::unknown();
                }
                let (ta, tb) = (self.types[a].clone(), self.types[b].clone());
                let both_conditions = ta.kind == Kind::Condition && tb.kind == Kind::Condition;
                if !both_conditions && !(ta.is_numeric() && tb.is_numeric()) {
                    let message = format!(
                        "`if` の `then` と `else` は同じ種類（どちらも数値、またはどちらもCondition）にします（{ta}, {tb}）"
                    );
                    self.error("DSL_TYPE_MISMATCH", message, id);
                    return Type::unknown();
                }
                if !both_conditions {
                    self.promote(a, b);
                }
                let (ta, tb) = (self.types[a].clone(), self.types[b].clone());
                if ta.unit() != tb.unit() {
                    let message = format!(
                        "`if` の `then` と `else` には同じ単位が必要です（{} と {}）。{}",
                        ta.unit().unwrap(),
                        tb.unit().unwrap(),
                        unit_fix(ta.unit().unwrap(), tb.unit().unwrap())
                    );
                    self.error("DSL_UNIT_MISMATCH", message, id);
                    return Type::unknown();
                }
                let Some(scope) = self.scope_of(id, &tx, &ta) else {
                    return Type::unknown();
                };
                let Some(scope) = self.scope_of(id, &condition(scope), &tb) else {
                    return Type::unknown();
                };
                match ta.unit() {
                    Some(unit) => number(unit.clone(), scope),
                    None => condition(scope),
                }
            }
            F::Random => {
                self.require_int(args[0], None, 0, "DSL_INVALID_PARAMETER", id);
                // The instruments (and days) it is drawn for are the primary input's.
                if let Some(primary) = self.source.decls.iter().find(|d| d.primary) {
                    self.used_aliases.insert(primary.alias.clone());
                }
                number(Unit::ratio(), Some(Scope::Instrument))
            }
            F::Sign => {
                if !tx.is_numeric() {
                    return mismatch(self, "数値");
                }
                // The sign of a value is a pure number, whatever the unit of the value.
                number(Unit::ratio(), tx.scope)
            }
            F::Abs | F::Log | F::Sqrt => {
                if !tx.is_numeric() {
                    return mismatch(self, "数値");
                }
                // An integer (the literal `5` of `sqrt(5)`) has no dimension: the result is a Ratio.
                if matches!(function, F::Log | F::Sqrt) && tx.unit() == Some(&Unit::Int) {
                    return number(Unit::ratio(), tx.scope);
                }
                if matches!(function, F::Log | F::Sqrt) && !tx.unit().unwrap().is_ratio() {
                    let message = format!(
                        "`{}` には無次元のRatioが必要です（{tx}）。値の比にしてから使います（例: `{}(s.close / lag(s.close, 1))`）",
                        function.name(),
                        function.name()
                    );
                    self.error("DSL_UNIT_MISMATCH", message, id);
                    return Type::unknown();
                }
                tx
            }
            F::IsFinite => {
                if !tx.is_numeric() {
                    return mismatch(self, "数値");
                }
                condition(tx.scope)
            }
            F::IsKnown => {
                if !matches!(tx.kind, Kind::Number(_) | Kind::Condition | Kind::Key) {
                    return mismatch(self, "数値またはCondition");
                }
                condition(tx.scope)
            }
            F::Clip | F::Between | F::DigitalScore | F::LinearScore | F::NormalScore => {
                if !tx.is_numeric() {
                    return mismatch(self, "数値");
                }
                let (lower, upper) = (args[1].unwrap(), args[2].unwrap());
                let mut bounds = [0.0; 2];
                for (i, bound) in [lower, upper].into_iter().enumerate() {
                    if self.types[bound].is_series() || !self.types[bound].is_numeric() {
                        let message = format!(
                            "`{}` の `{}` には数値の定数が必要です",
                            function.name(),
                            params[i + 1].name
                        );
                        self.error("DSL_INVALID_PARAMETER", message, id);
                        return Type::unknown();
                    }
                    self.promote(x, bound);
                    if self.types[bound].unit() != tx.unit() {
                        let message = format!(
                            "`{}` の `{}` は `x` と同じ単位にします（{} と {}）",
                            function.name(),
                            params[i + 1].name,
                            tx,
                            self.types[bound]
                        );
                        self.error("DSL_UNIT_MISMATCH", message, id);
                        return Type::unknown();
                    }
                    match self.statics[bound] {
                        Some(v) => bounds[i] = v,
                        None => {
                            self.error("DSL_INVALID_PARAMETER", "境界は有限の定数で指定します", id);
                            return Type::unknown();
                        }
                    }
                }
                let invalid = match function {
                    F::Clip | F::DigitalScore => bounds[0] > bounds[1],
                    F::LinearScore => bounds[0] >= bounds[1],
                    F::NormalScore => bounds[1] <= 0.0,
                    _ => false,
                };
                if invalid {
                    let message = match function {
                        F::NormalScore => "`width` は正の値にします",
                        F::LinearScore => "`lower < upper` にします",
                        _ => "`lower <= upper` にします",
                    };
                    self.error("DSL_INVALID_BOUNDS", message, id);
                    return Type::unknown();
                }
                match function {
                    F::Clip => tx,
                    F::Between => condition(tx.scope),
                    _ => number(Unit::ratio(), tx.scope),
                }
            }
            F::MonthStart => {
                if !tx.is_series() || !matches!(tx.kind, Kind::Number(_) | Kind::Condition) {
                    return mismatch(self, "数値またはConditionの系列");
                }
                tx
            }
            F::Lag => {
                if !tx.is_series() || !matches!(tx.kind, Kind::Number(_) | Kind::Condition) {
                    return mismatch(self, "数値またはConditionの系列");
                }
                self.require_int(args[1], None, 0, "DSL_NEGATIVE_LAG", id);
                tx
            }
            F::Difference | F::PctChange => {
                if !tx.is_series() || !tx.is_numeric() {
                    return mismatch(self, "数値の系列");
                }
                self.require_int(args[1], params[1].default, 1, "DSL_INVALID_WINDOW", id);
                if function == F::PctChange {
                    number(Unit::ratio(), tx.scope)
                } else {
                    tx
                }
            }
            F::RollingMean
            | F::Wma
            | F::RollingSum
            | F::RollingMin
            | F::RollingMax
            | F::RollingMedian
            | F::RollingStd
            | F::RollingMeanAbsDev
            | F::RollingZscore
            | F::RollingRank
            | F::Rci => {
                if !tx.is_series() || !tx.is_numeric() {
                    return mismatch(self, "数値の系列");
                }
                let minimum = if matches!(
                    function,
                    F::RollingStd | F::RollingZscore | F::RollingRank | F::Rci
                ) {
                    2
                } else {
                    1
                };
                self.require_int(args[1], None, minimum, "DSL_INVALID_WINDOW", id);
                if function == F::RollingStd {
                    self.require_ddof(args[2], id);
                }
                match function {
                    F::RollingZscore | F::Rci => number(Unit::ratio(), tx.scope),
                    F::RollingRank => number(Unit::base(Base::PercentileRank), tx.scope),
                    _ => tx,
                }
            }
            F::Alma => {
                if !tx.is_series() || !tx.is_numeric() {
                    return mismatch(self, "数値の系列");
                }
                self.require_int(args[1], None, 1, "DSL_INVALID_WINDOW", id);
                // `offset` (0 to 1: where in the window the weights peak) and `sigma` (above 0:
                // how narrow the peak is) are plain numbers written out, as Pine's 0.85 and 6.
                let mut numbers = [0.0; 2];
                for (i, slot) in numbers.iter_mut().enumerate() {
                    let node = args[i + 2].unwrap();
                    let value = (!self.types[node].is_series() && self.types[node].is_numeric())
                        .then(|| self.statics[node])
                        .flatten()
                        .filter(|v| v.is_finite());
                    match value {
                        Some(v) => *slot = v,
                        None => {
                            let message = format!(
                                "`alma` の `{}` には有限の数の定数が必要です",
                                params[i + 2].name
                            );
                            self.error("DSL_INVALID_PARAMETER", message, id);
                            return Type::unknown();
                        }
                    }
                }
                if !(0.0..=1.0).contains(&numbers[0]) || numbers[1] <= 0.0 {
                    self.error(
                        "DSL_INVALID_PARAMETER",
                        "`alma` の `offset` は 0 以上 1 以下、`sigma` は正の値にします（Pine の既定は 0.85 と 6）",
                        id,
                    );
                    return Type::unknown();
                }
                tx
            }
            F::RollingCorr | F::RollingBeta => {
                let y = args[1].unwrap();
                let ty = self.types[y].clone();
                if !tx.is_series() || !tx.is_numeric() {
                    return mismatch(self, "数値の系列");
                }
                if !ty.is_series() || !ty.is_numeric() {
                    let message = format!(
                        "`{}` の `y` には数値の系列が必要です（{ty}）",
                        function.name()
                    );
                    self.error("DSL_TYPE_MISMATCH", message, id);
                    return Type::unknown();
                }
                let Some(scope) = self.scope_of(id, &tx, &ty) else {
                    return Type::unknown();
                };
                self.require_int(args[2], None, 2, "DSL_INVALID_WINDOW", id);
                if function == F::RollingCorr {
                    number(Unit::ratio(), scope)
                } else {
                    number(tx.unit().unwrap().combine(ty.unit().unwrap(), -1), scope)
                }
            }
            F::RollingCorrWhen | F::RollingBetaWhen => {
                if !tx.is_series() || tx.kind != Kind::Condition {
                    let message = format!(
                        "`{}` の `condition` にはConditionの系列が必要です（{tx}）",
                        function.name()
                    );
                    self.error("DSL_TYPE_MISMATCH", message, id);
                    return Type::unknown();
                }
                let (tv, ty) = (
                    self.types[args[1].unwrap()].clone(),
                    self.types[args[2].unwrap()].clone(),
                );
                for (name, t) in [("x", &tv), ("y", &ty)] {
                    if !t.is_series() || !t.is_numeric() {
                        let message = format!(
                            "`{}` の `{name}` には数値の系列が必要です（{t}）",
                            function.name()
                        );
                        self.error("DSL_TYPE_MISMATCH", message, id);
                        return Type::unknown();
                    }
                }
                let Some(pair) = self.scope_of(id, &tv, &ty) else {
                    return Type::unknown();
                };
                let pair = Type {
                    scope: pair,
                    kind: tv.kind.clone(),
                };
                let Some(scope) = self.scope_of(id, &pair, &tx) else {
                    return Type::unknown();
                };
                self.require_int(args[3], None, 2, "DSL_INVALID_WINDOW", id);
                if function == F::RollingCorrWhen {
                    number(Unit::ratio(), scope)
                } else {
                    number(tv.unit().unwrap().combine(ty.unit().unwrap(), -1), scope)
                }
            }
            F::SwingPrice | F::SwingSide | F::SwingBars | F::SwingEvent | F::SwingOpen => {
                let name = function.name();
                let low = self.types[args[1].unwrap()].clone();
                if !tx.is_series() || !tx.is_numeric() || !low.is_series() || !low.is_numeric() {
                    let message = format!(
                        "`{name}` の `high` と `low` には数値の系列が必要です（{tx}, {low}）"
                    );
                    self.error("DSL_TYPE_MISMATCH", message, id);
                    return Type::unknown();
                }
                if tx.unit() != low.unit() {
                    let message = format!(
                        "`{name}` の `high` と `low` には同じ単位が必要です（{} と {}）",
                        tx.unit().unwrap(),
                        low.unit().unwrap()
                    );
                    self.error("DSL_UNIT_MISMATCH", message, id);
                    return Type::unknown();
                }
                let Some(scope) = self.scope_of(id, &tx, &low) else {
                    return Type::unknown();
                };
                self.require_int(args[2], None, 1, "DSL_INVALID_WINDOW", id);
                if params.len() == 4 {
                    self.require_nth(args[3], id);
                }
                match function {
                    F::SwingPrice | F::SwingOpen => Type { scope, ..tx },
                    _ => number(Unit::Int, scope),
                }
            }
            F::SupertrendLine | F::SupertrendSide => {
                let name = function.name();
                let lower = self.types[args[1].unwrap()].clone();
                let close = self.types[args[2].unwrap()].clone();
                if [&tx, &lower, &close]
                    .iter()
                    .any(|t| !t.is_series() || !t.is_numeric())
                {
                    let message = format!(
                        "`{name}` の `upper`・`lower`・`close` には数値の系列が必要です（{tx}, {lower}, {close}）"
                    );
                    self.error("DSL_TYPE_MISMATCH", message, id);
                    return Type::unknown();
                }
                if tx.unit() != lower.unit() || tx.unit() != close.unit() {
                    let message = format!(
                        "`{name}` の `upper`・`lower`・`close` には同じ単位が必要です（{}、{}、{}）",
                        tx.unit().unwrap(),
                        lower.unit().unwrap(),
                        close.unit().unwrap()
                    );
                    self.error("DSL_UNIT_MISMATCH", message, id);
                    return Type::unknown();
                }
                let Some(scope) = self.scope_of(id, &tx, &lower) else {
                    return Type::unknown();
                };
                let Some(scope) = self.scope_of(
                    id,
                    &Type {
                        scope,
                        ..tx.clone()
                    },
                    &close,
                ) else {
                    return Type::unknown();
                };
                match function {
                    F::SupertrendLine => Type { scope, ..tx },
                    _ => number(Unit::Int, scope),
                }
            }
            F::KnnEmbed | F::KnnCount | F::KnnDistance => {
                let name = function.name();
                let x = self.types[args[1].unwrap()].clone();
                if !tx.is_series() || !tx.is_numeric() || !x.is_series() || !x.is_numeric() {
                    let message =
                        format!("`{name}` の `s` と `x` には数値の系列が必要です（{tx}, {x}）");
                    self.error("DSL_TYPE_MISMATCH", message, id);
                    return Type::unknown();
                }
                let Some(scope) = self.scope_of(id, &tx, &x) else {
                    return Type::unknown();
                };
                use crate::functions::{
                    KNN_MAX_H, KNN_MAX_K, KNN_MAX_LOOKBACK, KNN_MAX_M, KNN_MAX_STEP,
                };
                // `gap` 0 (left out): `h`.
                for (at, least, most, what) in [
                    (2, 2, KNN_MAX_M, "m"),
                    (3, 1, KNN_MAX_STEP, "step"),
                    (4, 1, KNN_MAX_H, "h"),
                    (5, 1, KNN_MAX_K, "k"),
                    (6, 2, KNN_MAX_LOOKBACK, "lookback"),
                    (7, 0, KNN_MAX_LOOKBACK, "gap"),
                ] {
                    let value = match args.get(at).copied().flatten() {
                        None => Some(0),
                        Some(n) => match &self.source.ast.nodes[n].kind {
                            NodeKind::Literal(Literal::Int(v)) => Some(*v),
                            NodeKind::Param(name) => match self.param_value(name) {
                                ParamValue::Int(v) => Some(v),
                                _ => None,
                            },
                            _ => None,
                        },
                    };
                    if value.is_none_or(|v| !(least..=most).contains(&v)) {
                        self.error(
                            "DSL_INVALID_PARAMETER",
                            format!(
                                "`{name}` の `{what}` は{least}から{most}の整数の定数で指定します"
                            ),
                            id,
                        );
                    }
                }
                match function {
                    F::KnnEmbed => number(Unit::ratio(), scope),
                    F::KnnCount => number(Unit::Int, scope),
                    _ => Type { scope, ..tx },
                }
            }
            F::ValueWhen | F::MinSince | F::MaxSince | F::MeanSince => {
                let name = function.name();
                if !tx.is_series() || tx.kind != Kind::Condition {
                    let message =
                        format!("`{name}` の `condition` にはConditionの系列が必要です（{tx}）");
                    self.error("DSL_TYPE_MISMATCH", message, id);
                    return Type::unknown();
                }
                let value = self.types[args[1].unwrap()].clone();
                if !value.is_series() || !value.is_numeric() {
                    let message = format!("`{name}` の `x` には数値の系列が必要です（{value}）");
                    self.error("DSL_TYPE_MISMATCH", message, id);
                    return Type::unknown();
                }
                let Some(scope) = self.scope_of(id, &tx, &value) else {
                    return Type::unknown();
                };
                if function == F::ValueWhen {
                    self.require_nth(args[3], id);
                }
                let start = args[2].unwrap();
                if !matches!(
                    self.source.ast.nodes[start].kind,
                    NodeKind::Timestamp(_) | NodeKind::FirstDay
                ) {
                    self.error(
                        "DSL_INVALID_START",
                        "`start` には日付のliteralか `first` を書きます（例: start=\"2025-01-06\"、start=first）",
                        id,
                    );
                    return Type::unknown();
                }
                Type { scope, ..value }
            }
            F::WilderMean | F::Ema | F::CumulativeMax | F::CumulativeSum | F::BarsSince => {
                let wanted = if function == F::BarsSince {
                    tx.kind == Kind::Condition
                } else {
                    tx.is_numeric()
                };
                if !tx.is_series() || !wanted {
                    let expected = if function == F::BarsSince {
                        "Conditionの系列"
                    } else {
                        "数値の系列"
                    };
                    return mismatch(self, expected);
                }
                if matches!(function, F::WilderMean | F::Ema) {
                    self.require_int(args[1], None, 1, "DSL_INVALID_WINDOW", id);
                }
                let start = args[function.start_index()].unwrap();
                if !matches!(
                    self.source.ast.nodes[start].kind,
                    NodeKind::Timestamp(_) | NodeKind::FirstDay
                ) {
                    self.error(
                        "DSL_INVALID_START",
                        "`start` には日付のliteralか `first` を書きます（例: start=\"2025-01-06\"、start=first）",
                        id,
                    );
                    return Type::unknown();
                }
                if function == F::BarsSince {
                    number(Unit::Int, tx.scope)
                } else {
                    tx
                }
            }
            F::Rank
            | F::GroupRank
            | F::Sum
            | F::Count
            | F::Mean
            | F::GroupSum
            | F::GroupCount
            | F::GroupMean
            | F::TopN
            | F::GroupTopN => {
                if tx.scope != Some(Scope::Instrument) || !tx.is_numeric() {
                    return mismatch(self, "銘柄ごとの数値の系列");
                }
                if tx.unit().unwrap().is_adjusted() {
                    self.error(
                        "DSL_ADJUSTED_SCALE_CROSS_SECTION",
                        "分割調整した値（adj_*）は水準に意味がないため、銘柄をまたいで比べられません。終値で割った比率（例: pct_change(c.adj_close)）にしてから使ってください。株価の水準なら c.close を使います",
                        id,
                    );
                    return Type::unknown();
                }
                let keyed = matches!(
                    function,
                    F::GroupRank | F::GroupSum | F::GroupCount | F::GroupMean | F::GroupTopN
                );
                let group = if keyed {
                    let key = args[1].unwrap();
                    let alias = match &self.source.ast.nodes[key].kind {
                        NodeKind::Field { alias, .. } if self.types[key].kind == Kind::Key => {
                            alias.clone()
                        }
                        _ => {
                            let message = format!(
                                "`key` には業種キー（sector33の入力）が必要です（{}）",
                                self.types[key]
                            );
                            self.error("DSL_TYPE_MISMATCH", message, id);
                            return Type::unknown();
                        }
                    };
                    Some(alias)
                } else {
                    None
                };
                let unit = tx.unit().unwrap().clone();
                if matches!(function, F::TopN | F::GroupTopN) {
                    self.require_int(args[params.len() - 1], None, 1, "DSL_INVALID_PARAMETER", id);
                    return condition(tx.scope);
                }
                match function {
                    F::Rank | F::GroupRank => number(Unit::base(Base::PercentileRank), tx.scope),
                    F::Sum | F::Mean => number(unit, Some(Scope::Market)),
                    F::Count => number(Unit::Int, Some(Scope::Market)),
                    F::GroupCount => number(Unit::Int, group.map(Scope::Group)),
                    _ => number(unit, group.map(Scope::Group)),
                }
            }
        }
    }
}

fn literal_type(literal: Literal) -> (Type, Option<f64>) {
    match literal {
        Literal::Int(v) => (Type::scalar(Kind::Number(Unit::Int)), Some(v as f64)),
        Literal::Number(v) => (Type::scalar(Kind::Number(Unit::ratio())), Some(v)),
        // `true` / `false` and a Bool parameter are constant Conditions (no series scope): they
        // join `!`, `&`, `|`, `if` and the roles like any Condition (`!$f | c.close > 100`).
        Literal::Bool(v) => (condition(None), Some(f64::from(u8::from(v)))),
    }
}

/// What to do when two values of different units meet where one unit is needed (the
/// refusal `DSL_UNIT_MISMATCH` of an addition, a comparison, `max`/`min` or `if`): a short
/// way to write it, with an example that compiles (docs/spec/dsl.md §units).
fn unit_fix(a: &Unit, b: &Unit) -> &'static str {
    let one_is_ratio = a.is_ratio() != b.is_ratio();
    let price_and_adjusted = a.is_adjusted() != b.is_adjusted()
        && a.to_string().contains("Price")
        && b.to_string().contains("Price");
    if price_and_adjusted {
        "`close` と `adj_close` は別の単位です。どちらかにそろえます（例: `s.adj_close > rolling_mean(s.adj_close, 20)`）"
    } else if one_is_ratio {
        "円や株数の値は、割り算で比（Ratio）にして比べます（例: `s.close / lag(s.close, 1) > 1.02`、`pct_change(s.close, 5) > 0.02`）"
    } else {
        "同じ種類の値どうしで足し引き・比べます（例: `s.close > rolling_mean(s.close, 20)`）。種類の違う値は掛け算・割り算で合わせます（`s.close * s.volume`）。数字を直接書くと相手の単位になります（`s.close > 1000`）"
    }
}
