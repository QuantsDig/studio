//! QRP quantity engine (docs/spec/quantity-engine.md): from daily decisions to orders, fills,
//! cash, holdings and valuations, executed `NEXT_BAR_OPEN`.
//!
//! The engine is driven one observed market day (session) at a time, in this order:
//! [`Engine::open`] (share conversions, expiry of unheld BUY signals, SELL then BUY fills at
//! the session's open), [`Engine::close`] (the session's closes become known),
//! [`Engine::decide`] (the decision at D = the session's 18:00 JST) and [`Engine::valuate`].
//! It keeps only the cash, the holdings (with what the decisions read of them: the fill
//! prices, the sessions held, the highest high, the stage of a two-stage Exit and the
//! snapshots taken at the entry, [`PositionContext`]) and the pending signals; every fact
//! is returned to the caller as it is produced.
//!
//! Instruments are the caller's `u32` ordinals; their numeric order must be the order of the
//! instrument ids, which breaks ties and orders facts.

// No unsafe code in the computation (docs/spec/verification.md §1.1).
#![forbid(unsafe_code)]

mod money;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex};

use qrp_data::Date;
pub use rust_decimal::Decimal;

pub use money::{ShareConversion, share_ratio};
use money::{checked, decimal, float};

pub type Instrument = u32;

/// Whether a moment is a session's opening (00:00 UTC, the observation time) or its
/// decision time D (09:00 UTC = 18:00 JST).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum At {
    Open,
    Decision,
}

/// A moment of the daily timeline.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Moment {
    pub session: Date,
    pub at: At,
}

impl Moment {
    pub fn open(session: Date) -> Moment {
        Moment {
            session,
            at: At::Open,
        }
    }

    pub fn decision(session: Date) -> Moment {
        Moment {
            session,
            at: At::Decision,
        }
    }
}

impl fmt::Display for Moment {
    /// ISO 8601 in UTC, e.g. `2024-06-27T09:00:00Z`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let time = match self.at {
            At::Open => "00:00:00",
            At::Decision => "09:00:00",
        };
        write!(f, "{}T{time}Z", self.session)
    }
}

/// How the cash of an open is spread over the BUYs (quantity-engine.md §4.8). The default
/// (no limit) buys the most lots of each BUY in purchase order from the cash left.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Allocation {
    /// At most this many instruments held: a decision submits new BUYs only up to the free
    /// slots (held instruments not sold in full that day count), in purchase order, and
    /// no BUY for a held instrument. At the open the cash is split evenly over the BUYs
    /// that fill, then the rest buys one more lot each in purchase order while it can.
    pub max_positions: Option<u32>,
    /// The most a new BUY spends on one instrument, in yen (quantity-engine.md §4.8b): its
    /// lots are at most what this buys, counted at the hold. A held instrument is not
    /// bought again. With `max_positions` the slots are chosen as under the limit and each
    /// BUY is the smaller of the even share and this; alone there is no count limit.
    /// [`Sizing::AtDecision`] only. `None`: no such bound.
    pub position_budget: Option<u64>,
    /// The share of the held lots the first stage of a two-stage Exit sells, in (0, 1);
    /// `None` is a half. It sizes a SELL, not a BUY, and rides here because the Strategy's
    /// definition hands the engine its sizing choices in one value (strategy.md §4.5).
    pub exit1_ratio: Option<f64>,
    /// The same for the later stages (`exit2` to `exit4`), in order: the share of the lots of
    /// the first BUY each sells, `None` a half.
    pub exit_more_ratios: [Option<f64>; 3],
    /// The stages the Exit has (1 to 4; 0 is one): `position.stage` counts the stages sold, and
    /// the next stage is judged until it reaches this.
    pub exit_stages: u8,
    /// A run's explicit rule for a BUY of an instrument already held (no limit, quantity-engine.md
    /// §4.9). `None`: the legacy rule — under `max_positions` no adds (method M), without it
    /// the adds of §4.1. `Some`: the run holds no limit ([`Allocation::holding`]).
    pub add_buy: Option<AddBuy>,
    /// With `add_buy` or alone: the share of the equity at D that a BUY of an instrument not yet
    /// held leaves unspent (the cash kept for adds). In [0, 1). `None` is 0.
    pub reserve_ratio: Option<f64>,
}

/// What a run does with a BUY of an instrument it already holds (quantity-engine.md §4.9).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AddBuy {
    /// A held instrument is not a candidate: it is withheld ([`Withheld::Slots`], the code a
    /// held instrument has under the limit).
    Forbid,
    /// A held instrument is bought again from the cash left (§4.1): one position per instrument,
    /// its average price updated.
    Merge,
    /// A held instrument is bought again as a lot of its own (§4.9a): the buy's own fill price,
    /// stops and snapshots; the Exit is judged per lot and a SELL is made of the lots whose Exit
    /// holds. The first stage is the holding's: once, from the oldest lots. At most
    /// [`MAX_LOTS`] lots from the first BUY of an holding.
    Lots,
}

/// The most lots one holding takes from its first BUY to the day it is sold out
/// ([`AddBuy::Lots`]); a lot is named by its number, 0 for the first.
pub const MAX_LOTS: u16 = 64;

impl Allocation {
    /// The share of the lots of the first BUY that stage `stage` (0 for the first) sells.
    pub fn stage_ratio(&self, stage: u8) -> Option<f64> {
        match stage {
            0 => self.exit1_ratio,
            k => self
                .exit_more_ratios
                .get(usize::from(k) - 1)
                .copied()
                .flatten(),
        }
    }

    /// This allocation under a run's explicit holding rule. With neither `add_buy` nor
    /// `reserve_ratio` it is `self` unchanged. With either, the run holds no limit
    /// (`max_positions` is dropped: method M is not used), an
    /// omitted `add_buy` is [`AddBuy::Merge`], and `exit1_ratio` stays.
    pub fn holding(self, add_buy: Option<AddBuy>, reserve_ratio: Option<f64>) -> Allocation {
        if add_buy.is_none() && reserve_ratio.is_none() {
            return self;
        }
        Allocation {
            max_positions: None,
            position_budget: None,
            exit1_ratio: self.exit1_ratio,
            exit_more_ratios: self.exit_more_ratios,
            exit_stages: self.exit_stages,
            add_buy: Some(add_buy.unwrap_or(AddBuy::Merge)),
            reserve_ratio,
        }
    }

    /// Whether the run set its own holding rule ([`Allocation::holding`]).
    pub fn is_explicit(&self) -> bool {
        self.add_buy.is_some() || self.reserve_ratio.is_some()
    }
}

/// The lots a stage sells, the share `ratio` counted from the lots of the first BUY
/// (`entered`, a half without a ratio; rounded down) and never more than leaves one lot
/// of the `held` (a stage does not close the holding; the Exit does). With nothing added
/// `entered` is `held`, and this is [`first_stage_lots`]. 0 means the stage sells nothing:
/// it does not fire, and an order for it is cancelled.
pub fn stage_lots(entered: u64, held: u64, ratio: Option<f64>) -> u64 {
    first_stage_lots(entered, ratio).min(held.saturating_sub(1))
}

/// The lots the first stage of a two-stage Exit sells of `lots` held: `lots × ratio`
/// rounded down, and a half (`lots / 2`, rounded down) when there is no `ratio`. 0 means
/// the first stage sells nothing: it does not fire, and an order for it is cancelled.
pub fn first_stage_lots(lots: u64, ratio: Option<f64>) -> u64 {
    let Some(ratio) = ratio else {
        return lots / 2;
    };
    let Ok(ratio) = decimal(ratio) else {
        return 0;
    };
    (Decimal::from(lots) * ratio)
        .floor()
        .try_into()
        .unwrap_or(0)
}

/// When a BUY's lots are decided (quantity-engine.md §4.1).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Sizing {
    /// At the open, from the cash left after the open's SELLs and earlier BUYs. Only the
    /// tests use it; the screens, the MCP tools and Paper size at D.
    #[default]
    AtOpen,
    /// At the decision D, from D's cash alone, each lot holding what the broker holds of
    /// the buying power for an order placed before the open (user decision 2026-10-24).
    /// The open fills those lots, or fewer when the cash left does not buy them.
    AtDecision(BuyHold),
}

/// When the cash of a SELL buys (the account's rule: quantity-engine.md §4.1a).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Proceeds {
    /// From the next decision on: D's BUYs are sized from D's cash alone (user decision
    /// 2026-10-24).
    #[default]
    NextDecision,
    /// At the same open: D's BUYs are sized from D's cash and what D's SELLs are expected
    /// to bring at the latest closes, net of the commission. The open fills the SELLs
    /// first and then the BUYs, fewer lots when the cash there does not buy them. A SELL
    /// of an instrument D also buys brings nothing to the sizing (its cash may not pay a
    /// purchase of the same instrument on the same day).
    SameMorning,
}

/// The rules of the account a run trades in (quantity-engine.md §4.1a). The default is the
/// account every run had before the rules could be chosen: its results are unchanged.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Account {
    pub proceeds: Proceeds,
    pub funding: Funding,
}

/// What an account pays its BUYs with (quantity-engine.md §4.1b).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Funding {
    /// The account's own cash: a BUY is paid in full.
    #[default]
    Cash,
    /// Every BUY is a margin purchase: the broker lends the purchase price against the
    /// account's margin, charges interest for it, and closes the positions when the margin
    /// falls below the maintenance rate or the term ends.
    Margin(Margin),
}

/// The terms of a margin account (quantity-engine.md §4.1b). All of a run's BUYs are margin
/// purchases; the margin is cash alone (no securities stand in for it).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Margin {
    /// The margin a new position needs, as a share of its price (in (0, 1]).
    pub rate: Decimal,
    /// The least margin with which a position may be opened.
    pub min_margin: Decimal,
    /// The margin, as a share of the positions' purchase prices, below which the positions
    /// are closed (in [0, `rate`]).
    pub maintenance: Decimal,
    /// The interest of the loan per year (≥ 0).
    pub interest: Decimal,
    /// The months after which a position is closed (≥ 1).
    pub term_months: u32,
    /// The most the positions may owe as a multiple of the margin (> 0), when the account's
    /// holder opens less than `rate` allows; `None` for all the rate allows.
    pub max_leverage: Option<Decimal>,
}

/// The purchase a margin position still owes: the session it filled on and its price
/// (shares × fill price, without the commission).
#[derive(Clone, Copy)]
struct Tranche {
    entry: Date,
    gross: Decimal,
}

/// The state of a margin account ([`Funding::Margin`]).
#[derive(Clone)]
struct MarginBook {
    terms: Margin,
    /// What each held instrument owes, in buying order.
    owed: BTreeMap<Instrument, Vec<Tranche>>,
    /// The latest session opened: interest is counted up to it.
    session: Date,
    /// A margin call: the closes left before the decision that closes every position (0:
    /// that decision is due). No position is opened while it stands.
    call: Option<u8>,
    /// What the account can still open ([`Engine::budget`]) as a float, as of the latest
    /// open or close, for the pre-selection.
    power: f64,
}

impl MarginBook {
    /// The interest of `tranche` when it is repaid by a SELL of `session`: its price at the
    /// yearly rate for the days from its settlement to the SELL's, both counted, over 365.
    fn interest(&self, tranche: &Tranche, session: Date) -> Result<Decimal, EngineError> {
        let days = i64::from(settlement(session).0) - i64::from(settlement(tranche.entry).0) + 1;
        checked(
            tranche
                .gross
                .checked_mul(self.terms.interest)
                .and_then(|v| v.checked_mul(Decimal::from(days.max(1))))
                .and_then(|v| v.checked_div(Decimal::from(365))),
        )
    }

    /// A SELL of `session` of `sold` of the `held` shares of `instrument`: that share of
    /// each of its purchases is repaid, and their interest returned.
    fn repay(
        &mut self,
        instrument: Instrument,
        sold: u64,
        held: u64,
        session: Date,
    ) -> Result<Decimal, EngineError> {
        let Some(tranches) = self.owed.get(&instrument) else {
            return Ok(Decimal::ZERO);
        };
        let all = sold >= held;
        let share = if all {
            Decimal::ONE
        } else {
            checked(Decimal::from(sold).checked_div(Decimal::from(held)))?
        };
        let mut interest = Decimal::ZERO;
        let mut left = Vec::with_capacity(if all { 0 } else { tranches.len() });
        for tranche in tranches {
            let repaid = Tranche {
                entry: tranche.entry,
                gross: checked(tranche.gross.checked_mul(share))?,
            };
            interest = checked(interest.checked_add(self.interest(&repaid, session)?))?;
            if !all {
                left.push(Tranche {
                    entry: tranche.entry,
                    gross: tranche.gross - repaid.gross,
                });
            }
        }
        if all {
            self.owed.remove(&instrument);
        } else {
            self.owed.insert(instrument, left);
        }
        Ok(interest)
    }
}

/// The sessions between a close below the maintenance rate and the open that closes the
/// positions: the open of the third session after it (quantity-engine.md §4.1b).
const MARGIN_CALL_CLOSES: u8 = 2;

/// The day a trade of `session` settles (two nominal sessions later).
fn settlement(session: Date) -> Date {
    next_nominal_session(next_nominal_session(session))
}

/// `day` moved `months` ahead (the last day of the month when the month is shorter).
fn months_after(day: Date, months: u32) -> Date {
    let (year, month, d) = day.ymd();
    let index = year as i64 * 12 + i64::from(month - 1) + i64::from(months);
    let (year, month) = (index.div_euclid(12) as i32, index.rem_euclid(12) as u32 + 1);
    (0..4)
        .find_map(|back| Date::from_ymd(year, month, d.checked_sub(back)?))
        .unwrap_or(day)
}

/// What a broker holds of the buying power per share for a market BUY placed before the
/// open (the broker's rule, given by its provider: trading.md).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BuyHold {
    /// The upper price limit of D's close ([`upper_limit`]), with the commission.
    UpperLimit,
}

/// A broker's commission on one order, by the order's gross (costs.md §3). Amounts are
/// tax-included yen.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Fees {
    /// `gross × Costs::commission_rate` (the comparison approximation).
    #[default]
    Rate,
    /// `tiers[i].1` yen while the gross is at most `tiers[i].0` yen (ascending), else
    /// `beyond`. [`Costs::commission_rate`] must be 0.
    Tiered {
        tiers: &'static [(u32, u32)],
        beyond: u32,
    },
    /// `gross × rate`, at least `min`. [`Costs::commission_rate`] must be 0.
    RateMin { rate: Decimal, min: Decimal },
    /// Like `Tiered` while the gross is at most the last tier's edge; above it, `gross ×
    /// rate` with the yen below one cut off, plus `add`, at most `cap` yen (the cap is at
    /// least the last tier's amount, so the commission never falls as the gross grows).
    /// [`Costs::commission_rate`] must be 0.
    TieredRate {
        tiers: &'static [(u32, u32)],
        rate: Decimal,
        add: u32,
        cap: u32,
    },
}

/// One lot of a BUY sized at D: what it holds, the most lots under the cap, and its gross
/// (zero unless the commission is by the order's gross).
type SizedLot = (Decimal, u64, Decimal);

/// Why [`Engine::limit_buys`] withheld a BUY.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Withheld {
    /// No free slot, or the instrument is held (no adds under the limit).
    Slots,
    /// Passed over: one lot at the latest close costs more than the even share of the
    /// cash, and the next BUY took its slot.
    Share,
    /// [`Sizing::AtDecision`] without a holding limit: D's cash left by the earlier BUYs
    /// does not buy one lot at the upper price limit.
    Cash,
    /// A person passed over the candidate ([`BuyGate`], [`Choice::Pass`]).
    Passed,
    /// The person was not asked about the candidate ([`Choice::Unasked`]): the free slots
    /// were full, or the person stood aside.
    Unasked,
}

/// One new BUY a person is asked about (the practice, docs/spec/practice.md): the
/// candidate of the day's purchase order that is not held.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct GateCandidate {
    pub instrument: Instrument,
    /// The position in the day's purchase order (from 1).
    pub rank: u32,
    /// The cost of one lot at the latest close, as the allocation counts it
    /// (quantity-engine.md §4.1); `None` when the close is not a price.
    pub lot_cost: Option<Decimal>,
}

/// What the engine tells the person about the day.
#[derive(Clone, PartialEq, Debug)]
pub struct GateDay {
    /// The decision day D.
    pub decision: Date,
    /// D's cash.
    pub cash: Decimal,
    /// With a holding limit, the free slots for new BUYs at D.
    pub free_slots: Option<usize>,
    /// The instruments held at D.
    pub holdings: usize,
    /// The held instruments whose Exit holds at D, sold at the next session's open: the
    /// slots they free are in `free_slots`.
    pub selling: Vec<Instrument>,
}

/// A person's choice about one candidate.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Buy,
    Pass,
    /// Not asked: the BUY is withheld, and the decision says so.
    Unasked,
}

/// A person's answer for the day.
#[derive(Clone, PartialEq, Debug)]
pub enum GateAnswer {
    /// One choice per candidate, in the order given.
    Choices(Vec<Choice>),
    /// The person has not decided the day yet: the run stops there
    /// ([`EngineError::DecisionPending`]).
    Pending,
}

/// A person who chooses which of the day's new BUYs the engine submits (the practice). It
/// sits between the purchase order and the allocation of [`Engine::limit_buys`]: the BUYs it
/// keeps are renumbered from 1 and then go through the holding limit and the cash as ever.
pub trait BuyGate: Send {
    fn answer(&mut self, day: &GateDay, candidates: &[GateCandidate]) -> GateAnswer;
}

/// A shared [`BuyGate`] (an engine is cloned, and the caller reads the gate's state after
/// the run).
pub type GateHandle = Arc<Mutex<dyn BuyGate>>;

/// Per-trade costs of the whole run.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Costs {
    pub commission_rate: f64,
    pub slippage_bps: f64,
    /// Whether each SELL withholds the tax on the year's realized gain, as a withholding
    /// account does (costs.md §4). The tax is part of the fill's `cost` (and its `tax`).
    pub withholding_tax: bool,
}

/// The tax on a listed-share gain (costs.md §4.1): income tax with the reconstruction
/// surtax 15.315% and the resident tax 5%, each cut down to the yen.
const INCOME_TAX_RATE: Decimal = Decimal::from_parts(15315, 0, 0, false, 5);
const RESIDENT_TAX_RATE: Decimal = Decimal::from_parts(5, 0, 0, false, 2);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Direction {
    Buy,
    Sell,
}

impl Direction {
    pub fn code(self) -> &'static str {
        match self {
            Direction::Buy => "BUY",
            Direction::Sell => "SELL",
        }
    }
}

/// Why an order was submitted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Submission {
    EntryNew,
    EntryAdd,
    ExitAll,
    /// The first stage of a staged Exit: a share of the lots of the first BUY (a half unless
    /// the Strategy says otherwise; rounded down) once per position.
    ExitStage1,
    /// The second, third and fourth stages: the same, once each, in order.
    ExitStage2,
    ExitStage3,
    ExitStage4,
    /// The whole holding, because a delisting notice is usable (strategy.md §4.3a). It
    /// replaces nothing the Exit sold: an Exit that holds is `ExitAll`.
    ExitDelisting,
    /// The whole holding of a margin account whose margin fell below the maintenance rate
    /// (quantity-engine.md §4.1b).
    ExitMarginCall,
    /// The whole holding of a margin account at the end of its term.
    ExitMarginTerm,
}

impl Submission {
    /// The stage (0 for the first) an `EXIT_STAGE…` sells.
    pub fn stage(self) -> Option<u8> {
        match self {
            Submission::ExitStage1 => Some(0),
            Submission::ExitStage2 => Some(1),
            Submission::ExitStage3 => Some(2),
            Submission::ExitStage4 => Some(3),
            _ => None,
        }
    }

    /// The submission of stage `stage` (0 for the first; later than the fourth is the fourth).
    pub fn of_stage(stage: u8) -> Submission {
        match stage {
            0 => Submission::ExitStage1,
            1 => Submission::ExitStage2,
            2 => Submission::ExitStage3,
            _ => Submission::ExitStage4,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Submission::EntryNew => "ENTRY_NEW",
            Submission::EntryAdd => "ENTRY_ADD",
            Submission::ExitAll => "EXIT_ALL",
            Submission::ExitStage1 => "EXIT_STAGE1",
            Submission::ExitStage2 => "EXIT_STAGE2",
            Submission::ExitStage3 => "EXIT_STAGE3",
            Submission::ExitStage4 => "EXIT_STAGE4",
            Submission::ExitDelisting => "EXIT_DELISTING",
            Submission::ExitMarginCall => "EXIT_MARGIN_CALL",
            Submission::ExitMarginTerm => "EXIT_MARGIN_TERM",
        }
    }
}

/// How an order was resolved. The engine resolves orders only as `Filled` (at the next
/// open) or `Cancelled` (replaced by a later decision); a zero BUY quantity and an expired
/// signal leave no order, and a signal still pending at the end stays a signal.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Status {
    Filled,
    Rejected,
    Unfilled,
    Cancelled,
}

impl Status {
    pub const ALL: [Status; 4] = [
        Status::Filled,
        Status::Rejected,
        Status::Unfilled,
        Status::Cancelled,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Status::Filled => "FILLED",
            Status::Rejected => "REJECTED",
            Status::Unfilled => "UNFILLED",
            Status::Cancelled => "CANCELLED",
        }
    }
}

/// One execution at a session's open. `quantity` is negative for a SELL.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Fill {
    pub instrument: Instrument,
    pub session: Date,
    pub quantity: i64,
    pub price: f64,
    /// The commission and the tax withheld (negative: refunded) by this fill.
    pub cost: f64,
    /// The part of `cost` that is tax (0 without `withholding_tax`).
    pub tax: f64,
    /// The interest a SELL of a margin position pays for its loan (not in `cost`; 0 for a
    /// cash account).
    pub interest: f64,
}

/// A resolved order.
#[derive(Clone, PartialEq, Debug)]
pub struct OrderFact {
    pub order_id: u64,
    pub instrument: Instrument,
    /// The session whose decision time submitted the order.
    pub decision: Date,
    pub resolution: Moment,
    pub direction: Direction,
    /// The BUY's position in its day's purchase order (1-based).
    pub priority: Option<u32>,
    pub submission: Submission,
    /// What the caller gave for an `EXIT_ALL` ([`Engine::decide_with_terms`]); 0 for the
    /// other orders.
    pub exit_term: u8,
    /// The lot the order buys (a BUY: its number, 0 unless the run adds lots) or sells (a SELL
    /// of a run that adds lots: one order per lot; 0 otherwise). See [`AddBuy::Lots`].
    pub lot: u16,
    pub status: Status,
    pub fill: Option<Fill>,
    pub cash_before: Option<f64>,
    pub cash_after: Option<f64>,
}

/// Held shares converted at a session's open. A conversion that leaves a fraction of a
/// share keeps the whole shares (rounded down) and pays the fraction in cash
/// (quantity-engine.md §4.5); `quantity_after` 0 closes the position.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ShareAdjustment {
    pub instrument: Instrument,
    pub session: Date,
    pub factor: f64,
    pub quantity_before: u64,
    pub quantity_after: u64,
    /// The new shares cut off by the rounding down (below 1; 0 without a fraction).
    pub fraction: f64,
    /// The cash paid for `fraction` at the latest known close restated per new share (or
    /// the restated average fill price before the first close), without costs.
    pub cash_in_lieu: f64,
    /// The tax withheld from `cash_in_lieu` (negative: refunded; 0 without `withholding_tax`).
    pub tax: f64,
}

/// Why a holding of a delisted instrument was settled by the engine instead of sold
/// (quantity-engine.md §4.6a).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SettlementReason {
    /// No notice could have sold it before the delisting day: the decision day is unknown
    /// (the row is usable from the delisting day itself).
    NoNotice,
    /// A notice was usable before the delisting day, and the holding was not sold (the sale
    /// was still pending, or never filled).
    NoticeUnsold,
}

impl SettlementReason {
    pub fn code(self) -> &'static str {
        match self {
            SettlementReason::NoNotice => "NO_NOTICE",
            SettlementReason::NoticeUnsold => "NOTICE_UNSOLD",
        }
    }
}

/// A holding of an instrument that was delisted, cashed in at the delisting day's open at its
/// latest known close (an estimate of what the holder received, quantity-engine.md §4.6a).
/// Not a fill: no order, no commission.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settlement {
    pub instrument: Instrument,
    pub session: Date,
    pub quantity: u64,
    /// The latest known close (restated per share), or the average fill price before the
    /// first close.
    pub price: f64,
    /// `quantity` × `price`, before the tax.
    pub cash_in: f64,
    /// The tax withheld from `cash_in` (negative: refunded; 0 without `withholding_tax`).
    pub tax: f64,
    /// The interest a margin position pays for its loan out of `cash_in` (0 for a cash
    /// account).
    pub interest: f64,
    pub reason: SettlementReason,
}

/// A session's priced row (unadjusted).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Bar {
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
}

/// A session's `daily_adjustment` row of one instrument.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum FactorRow {
    Absent,
    Null,
    Value(f64),
}

/// The Data Plane rows of one session, by instrument.
pub trait Quotes {
    fn bar(&self, instrument: Instrument) -> Option<Bar>;
    fn factor(&self, instrument: Instrument) -> FactorRow;
    /// The calendar year of the settlement date of a trade filled at the open of
    /// `session`: two market days later. The default counts weekdays other than the
    /// exchange's year-end and new-year closure ([`next_nominal_session`]), which is right
    /// except around other holidays; a caller with the calendar overrides it.
    fn settlement_year(&self, session: Date) -> i32 {
        next_nominal_session(next_nominal_session(session)).ymd().0
    }

    /// Whether a holding of `instrument` with no price row at this session is the holding of
    /// a delisted instrument that the engine settles at the latest known close: a delisting
    /// notice states a delisting day on or before the session and is usable. The default
    /// settles nothing, so that a holding without a price row stays carried as it is.
    fn delisting_settlement(&self, _instrument: Instrument) -> Option<SettlementReason> {
        None
    }

    /// The session's traded volume of `instrument` in shares (unadjusted); `None` without a
    /// row or a volume. The default has none, so that a caller without volumes caps no BUY.
    fn volume(&self, _instrument: Instrument) -> Option<f64> {
        None
    }

    /// Whether the exchange stopped all trading for the whole of this session (the all-day
    /// halt of 2020-10-01, known-limits K37), so that no instrument has a row. The exchange
    /// carried none of the orders accepted before it into the later days, so a pending SELL
    /// or ADD BUY decided before the session is cancelled at its open instead of being
    /// carried to the next session with rows. The default is no halt.
    fn market_halted(&self) -> bool {
        false
    }

    /// The open of each of `instruments` (in instrument order) into `opens` (cleared first):
    /// `Some(bar.open)` of [`Quotes::bar`], `None` without a row. An implementation may look
    /// the rows up in a batch.
    fn opens(&self, instruments: &[Instrument], opens: &mut Vec<Option<f64>>) {
        opens.clear();
        opens.extend(instruments.iter().map(|&i| self.bar(i).map(|bar| bar.open)));
    }
}

/// One instrument's decision at D. Every held or pending instrument observed on the
/// session must have one.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Candidate {
    pub instrument: Instrument,
    /// The Exit value; `None` when unknown. An unknown Exit is no Exit on the day: a holding
    /// is kept, and a pending order is kept unchanged (quantity-engine.md §4.6).
    pub exit: Option<bool>,
    /// The position in the day's purchase order when the Entry permits a BUY (score ≥
    /// threshold, Filter absent or true, order-qualified, Exit not true).
    pub buy_rank: Option<u32>,
    /// The next stage of a staged Exit holds (false when unknown or absent): the first
    /// stage, or the stage after the ones `position.stage` counts as sold. It sells its
    /// share of the lots of the first BUY (a half unless the Strategy says otherwise;
    /// rounded down, at most what leaves one lot) when the Exit does not hold, the
    /// position has stages left and that share is at least one lot.
    pub exit1: bool,
    /// A delisting notice of the instrument is usable in this decision. It sells the whole
    /// holding (`EXIT_DELISTING`) unless the Exit does, whatever the Exit's value (unknown
    /// included), and it takes the instrument's pending BUY back: no new or added purchase
    /// follows (`buy_rank` is ignored).
    pub delisting: bool,
}

impl Candidate {
    /// The decision sells the whole holding: the Exit holds, or a delisting notice is usable.
    pub fn sells_all(&self) -> bool {
        self.exit == Some(true) || self.delisting
    }
}

/// A run that cannot continue (fail-closed).
#[derive(Clone, PartialEq, Debug)]
pub enum EngineError {
    InitialCashInvalid,
    CostModelUnsupported,
    ShareFactorUnavailable {
        instrument: Instrument,
        session: Date,
    },
    ShareFactorNotARatio {
        factor: f64,
    },
    QuantityNotExactlyRepresentable,
    CashNegative,
    ValuationPriceUnavailable {
        instrument: Instrument,
    },
    /// Held or pending instruments observed on the session without a decision at D, in
    /// instrument order (the caller gave no [`Candidate`] for them).
    InputMissing {
        decision: Date,
        instruments: Vec<Instrument>,
    },
    /// [`Sizing::AtDecision`]: a BUY that [`Engine::limit_buys`] did not size (the caller
    /// did not call it before [`Engine::decide`]).
    BuyNotSized {
        decision: Date,
        instrument: Instrument,
    },
    /// A price or amount outside the decimal range.
    Arithmetic,
    /// The [`BuyGate`] has no answer for D yet (the practice waits for the person).
    DecisionPending {
        decision: Date,
    },
    /// The [`BuyGate`] answered with a different number of choices than candidates.
    GateAnswerInvalid {
        decision: Date,
    },
    /// The run's explicit holding rule (`add_buy`, `reserve_ratio`) is sized at D only
    /// ([`Sizing::AtDecision`]); [`Sizing::AtOpen`] does not support it.
    HoldingRuleUnsupported,
    /// `reserve_ratio` is not a finite number in [0, 1).
    ReserveRatioInvalid,
}

impl EngineError {
    pub fn code(&self) -> &'static str {
        match self {
            EngineError::InitialCashInvalid => "TRADING_INITIAL_CASH_INVALID",
            EngineError::CostModelUnsupported => "ORDER_COST_MODEL_UNSUPPORTED",
            EngineError::ShareFactorUnavailable { .. } => "ORDER_SHARE_FACTOR_UNAVAILABLE",
            EngineError::ShareFactorNotARatio { .. } => "ORDER_SHARE_FACTOR_NOT_A_RATIO",
            EngineError::QuantityNotExactlyRepresentable => {
                "ORDER_QUANTITY_NOT_EXACTLY_REPRESENTABLE"
            }
            EngineError::CashNegative => "ORDER_CASH_NEGATIVE",
            EngineError::ValuationPriceUnavailable { .. } => "ORDER_VALUATION_PRICE_UNAVAILABLE",
            EngineError::InputMissing { .. } => "ORDER_HELD_OR_PENDING_INPUT_MISSING",
            EngineError::BuyNotSized { .. } => "ORDER_BUY_NOT_SIZED",
            EngineError::Arithmetic => "ORDER_AMOUNT_OUT_OF_RANGE",
            EngineError::DecisionPending { .. } => "PRACTICE_DECISION_PENDING",
            EngineError::GateAnswerInvalid { .. } => "PRACTICE_GATE_ANSWER_INVALID",
            EngineError::HoldingRuleUnsupported => "ORDER_HOLDING_RULE_UNSUPPORTED",
            EngineError::ReserveRatioInvalid => "ORDER_RESERVE_RATIO_INVALID",
        }
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {self:?}", self.code())
    }
}

impl std::error::Error for EngineError {}

/// How a session's volume bounded one BUY (quantity-engine.md §4.2a): the lots wanted
/// before the bound (the fewest of the plan and what the cash left buys), the volume, and
/// the lots filled (0: released without an order).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct VolumeLimit {
    pub order_id: u64,
    pub instrument: Instrument,
    pub session: Date,
    pub lots_before: u64,
    pub unit: u64,
    /// The session's traded volume in shares (unadjusted).
    pub volume: f64,
    pub lots_filled: u64,
    /// The price the lots fill at (the open with the slippage); only a fill has one.
    pub price: Option<f64>,
}

/// What one session's opening did, in execution order.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Opening {
    pub adjustments: Vec<ShareAdjustment>,
    /// The filled orders, each with its fill, and a first-stage SELL that a conversion at
    /// this open left without two lots (cancelled, no fill).
    pub orders: Vec<OrderFact>,
    /// BUY signals of unheld instruments without a row at the session: expired without an
    /// order.
    pub expired_buys: u64,
    /// Due BUY signals whose lot the cash left does not buy: released without an order.
    pub released_buys: u64,
    /// Due BUY signals whose lot the session's volume does not allow ([`VOLUME_SHARE`]):
    /// released without an order.
    pub volume_released: u64,
    /// Filled BUYs cut to fewer lots by the session's volume (counted in the fills too).
    pub volume_capped: u64,
    /// Pending SELLs and ADD BUYs that stayed pending because the open was stuck at a price
    /// limit (quantity-engine.md §4.2a), one per order and session.
    pub limit_day_waits: u64,
    /// What the session's volume did to each BUY that had one (filled or released), in
    /// execution order. A record of facts; it changes nothing the engine does.
    pub volume_limits: Vec<VolumeLimit>,
    /// The holdings of delisted instruments cashed in at this open, in instrument order.
    pub settlements: Vec<Settlement>,
}

/// One held position valued at its latest known close.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PositionValue {
    pub instrument: Instrument,
    pub quantity: u64,
    pub price: f64,
    pub market_value: f64,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Valuation {
    pub cash: f64,
    pub equity: f64,
    /// In instrument order.
    pub positions: Vec<PositionValue>,
}

/// One value a Strategy took at the decision of a position's first BUY (a snapshot,
/// `position.snap.<name>`): the value, or the caller's code (not 0) of why it is unknown.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SnapshotCell {
    pub value: f64,
    /// 0 for a known value.
    pub unknown: u8,
}

/// What a decision at D reads of a held position (docs/spec/strategy.md). Prices are per
/// share of D: restated by a share conversion, as the latest close is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct PositionContext<'a> {
    /// Sessions since the session of the first fill (0 on that session).
    pub bars_held: u64,
    /// The average fill price of the BUYs (slippage included, commission not).
    pub entry_price: f64,
    pub first_entry_price: f64,
    /// The highest high from the session of the first fill to D.
    pub high_since_entry: f64,
    /// The lowest low from the session of the first fill to D.
    pub low_since_entry: f64,
    /// The highest close from the session of the first fill to D.
    pub close_high_since_entry: f64,
    /// Held lots: shares ÷ the trading unit, rounded down.
    pub lots: u64,
    /// The lots of the first BUY (shares ÷ the trading unit, rounded down): what the first
    /// stage's share counts from, whatever was added or sold since ([`stage_lots`]).
    pub entered_lots: u64,
    /// 0 before the first stage of a two-stage Exit filled, then 1.
    pub stage: u8,
    pub snapshot: &'a [SnapshotCell],
}

/// A signal still pending at the end of a run: decided at D, to be executed at the next
/// open (quantity-engine.md §4.4: not an order yet).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct OpenSignal {
    pub order_id: u64,
    pub instrument: Instrument,
    /// The session whose decision time submitted it.
    pub decision: Date,
    pub direction: Direction,
    /// The BUY's position in its day's purchase order (1-based).
    pub priority: Option<u32>,
    pub submission: Submission,
}

/// Quantities stay exactly representable as floats on screen.
const MAX_QUANTITY: u64 = 1 << 53;

#[derive(Clone)]
struct Position {
    quantity: u64,
    /// The shares of the first BUY, restated per new share after a conversion: what the
    /// first stage's share counts from ([`stage_lots`]).
    entered: u64,
    /// The latest known close, restated per new share after a conversion.
    close: Option<Decimal>,
    /// The average fill price of the BUYs and the first fill's price, restated per new
    /// share after a conversion.
    entry_price: Decimal,
    first_price: Decimal,
    /// The highest high and the lowest low since the first fill (NaN before its first
    /// close), restated.
    high: f64,
    low: f64,
    /// The highest close since the first fill (NaN before the first), restated.
    close_high: f64,
    bars: u64,
    stage: u8,
    snapshot: Box<[SnapshotCell]>,
    /// The number of the lot these fields are (the first BUY's, 0, until it is sold while
    /// later lots are held), and the number the next lot takes ([`AddBuy::Lots`]).
    lot: u16,
    next_lot: u16,
    /// The lots bought after this one, in buying order ([`AddBuy::Lots`]; empty otherwise).
    /// `quantity` is the shares of all the lots; this lot's are `quantity` less theirs, and
    /// `entry_price` and `first_price` are its own price when lots are added.
    later: Later,
}

/// A lot bought after the position's first ([`AddBuy::Lots`]): its own fill, stops and stage.
#[derive(Clone)]
struct Lot {
    number: u16,
    quantity: u64,
    price: Decimal,
    high: f64,
    low: f64,
    close_high: f64,
    bars: u64,
    snapshot: Box<[SnapshotCell]>,
}

/// The lots bought after a position's first: one pointer (null when there are none, the
/// default), so a position that never adds a lot is no larger than before lots existed.
// The box is the point: a `Vec` there is 24 bytes in every position.
#[allow(clippy::box_collection)]
#[derive(Clone, Default)]
struct Later(Option<Box<Vec<Lot>>>);

impl Later {
    fn push(&mut self, lot: Lot) {
        self.0.get_or_insert_with(Default::default).push(lot);
    }

    fn remove(&mut self, at: usize) -> Lot {
        let lots = self.0.as_mut().expect("a lot to remove");
        let lot = lots.remove(at);
        if lots.is_empty() {
            self.0 = None;
        }
        lot
    }

    fn retain(&mut self, keep: impl FnMut(&Lot) -> bool) {
        if let Some(lots) = &mut self.0 {
            lots.retain(keep);
            if lots.is_empty() {
                self.0 = None;
            }
        }
    }
}

impl std::ops::Deref for Later {
    type Target = [Lot];
    fn deref(&self) -> &[Lot] {
        self.0.as_deref().map_or(&[], |lots| lots.as_slice())
    }
}

impl std::ops::DerefMut for Later {
    fn deref_mut(&mut self) -> &mut [Lot] {
        self.0
            .as_deref_mut()
            .map_or(&mut [], |lots| lots.as_mut_slice())
    }
}

impl Position {
    /// The shares of the lot the position's own fields are.
    fn first_quantity(&self) -> u64 {
        self.quantity - self.later.iter().map(|l| l.quantity).sum::<u64>()
    }

    /// Makes the first of the later lots the position's own fields, after the lot they were
    /// is sold (`first` shares of it were sold out).
    fn promote(&mut self) {
        let next = self.later.remove(0);
        self.entry_price = next.price;
        self.first_price = next.price;
        self.high = next.high;
        self.low = next.low;
        self.close_high = next.close_high;
        self.bars = next.bars;
        self.snapshot = next.snapshot;
        self.lot = next.number;
    }
}

impl Position {
    /// The price a holding is valued at: its latest close, or its average fill price
    /// before its first close.
    fn mark(&self) -> Decimal {
        self.close.unwrap_or(self.entry_price)
    }
}

#[derive(Clone, Copy)]
struct Pending {
    order_id: u64,
    decision: Date,
    direction: Direction,
    priority: Option<u32>,
    submission: Submission,
    exit_term: u8,
    /// A BUY's lots decided at D ([`Sizing::AtDecision`]); of a SELL of a run that adds lots,
    /// the numbers of the lots it sells, as bits (see [`Pending::sold_lots`]). The one field
    /// keeps a pending order no larger than it was before lots.
    lots: Option<u64>,
    /// A BUY's base price for the price limits: D's close, unadjusted (known with
    /// [`Sizing::AtDecision`] only).
    base: Option<f64>,
}

impl Pending {
    /// A SELL of a run that adds lots: the numbers of the lots it sells, as bits (0 is the
    /// whole holding, one order). It has one order id per lot from `order_id` up, in lot order.
    fn sold_lots(&self) -> u64 {
        match self.direction {
            Direction::Sell => self.lots.unwrap_or(0),
            Direction::Buy => 0,
        }
    }
}

/// A due order at an open, with the session's open of its instrument.
#[derive(Clone, Copy)]
struct Due {
    instrument: Instrument,
    open: f64,
    /// A BUY's session volume ([`Quotes::volume`]).
    volume: Option<f64>,
    order: Pending,
}

/// The order in which due orders fill at an open: SELLs before BUYs, then by decision
/// session, priority and instrument.
fn due_key(due: &Due) -> (bool, Date, u32, Instrument) {
    (
        due.order.direction == Direction::Buy,
        due.order.decision,
        due.order.priority.unwrap_or(0),
        due.instrument,
    )
}

/// Puts due BUYs into fill order ([`due_key`]). A day's BUYs come from one decision with
/// the priorities 1..=len, which places each at its priority without a sort; any other set
/// is sorted.
/// The positions of `buys` in the order they fill ([`due_key`]), into `slots`. On the usual
/// day the BUYs are one decision's with the priorities 1..=len, and each is placed at its
/// priority without sorting.
fn buys_in_order(buys: &[Due], slots: &mut Vec<u32>) {
    let len = buys.len();
    let decision = buys.first().map(|b| b.order.decision);
    slots.clear();
    slots.resize(len, u32::MAX);
    let placed = buys
        .iter()
        .enumerate()
        .all(|(k, b)| match b.order.priority.map(|p| p as usize) {
            Some(p @ 1..) if p <= len && Some(b.order.decision) == decision => {
                let slot = &mut slots[p - 1];
                let free = *slot == u32::MAX;
                *slot = k as u32;
                free
            }
            _ => false,
        });
    if !placed {
        // The keys are distinct (they end with the instrument).
        slots.clear();
        slots.extend(0..len as u32);
        slots.sort_unstable_by_key(|&k| due_key(&buys[k as usize]));
    }
}

#[derive(Clone)]
pub struct Engine {
    unit: u64,
    /// The instruments whose trading unit is not `unit` ([`Engine::with_units`]); empty for
    /// a run where every instrument trades in `unit`.
    units: HashMap<Instrument, u64>,
    /// Whether the openings record the volume bound ([`Engine::with_volume_records`]).
    volume_records: bool,
    commission: Decimal,
    fees: Fees,
    slip: Decimal,
    cash: Decimal,
    /// `cash` and the cost of one lot per unit price as floats, for the pre-selection's
    /// fast path.
    cash_float: f64,
    lot_factor: f64,
    /// `lot_factor` while the commission is a rate, so that a float comparison decides an
    /// affordable lot; infinite otherwise (a fee by the order's gross is only known
    /// exactly).
    afford_factor: f64,
    /// How many lots the pre-selection at D needs the cash to buy ([`Engine::with_preselect_lots`]).
    preselect_lots: u64,
    positions: BTreeMap<Instrument, Position>,
    /// In instrument order.
    pending: Vec<(Instrument, Pending)>,
    last_order_id: u64,
    /// Reused by [`Engine::open`]: the BUYs' fill order, the due SELLs and BUYs, and the
    /// pending orders' spare list.
    slots: Vec<u32>,
    sells: Vec<Due>,
    buys: Vec<Due>,
    spare: Vec<(Instrument, Pending)>,
    /// Reused by [`Engine::open`] (the pending orders' instruments and their opens) and by
    /// [`Engine::decide`] (the held instruments).
    instruments: Vec<Instrument>,
    opens: Vec<Option<f64>>,
    /// Per snapshot: whether its value is a price per share (restated by a conversion).
    per_share: Vec<bool>,
    /// The snapshots of the pending entry BUYs ([`Engine::set_snapshot`]), by order id.
    snapshots: BTreeMap<u64, Box<[SnapshotCell]>>,
    allocation: Allocation,
    /// Reused by [`Engine::open`]: per due BUY (in fill order), the lots the allocation
    /// gives it.
    lots: Vec<u64>,
    sizing: Sizing,
    proceeds: Proceeds,
    /// A margin account's terms and loans ([`Funding::Margin`]); `None` for a cash account.
    margin: Option<Box<MarginBook>>,
    /// With [`Proceeds::SameMorning`]: the holdings at their latest closes, the most the
    /// day's SELLs can bring ([`Engine::close`] sets it). 0 otherwise.
    sell_bound: f64,
    /// With [`Sizing::AtDecision`]: the lots [`Engine::limit_buys`] decided for the day's
    /// BUYs, in instrument order, taken by [`Engine::decide`].
    planned: Vec<(Instrument, u64, f64)>,
    /// Reused by [`Engine::size_buys`]: the BUYs' purchase order and why each candidate's
    /// BUY is withheld.
    ranked: Vec<usize>,
    withheld: Vec<Option<Withheld>>,
    /// With `withholding_tax`: the acquisition costs and the tax withheld so far.
    tax: Option<Box<TaxLedger>>,
    /// A person who chooses the day's new BUYs ([`Engine::with_gate`]).
    gate: Option<GateHandle>,
    /// The decision days on which no BUY is submitted ([`Engine::with_halted_buys`]), sorted.
    halted: Vec<Date>,
    /// With [`AddBuy::Lots`]: what the caller judged per lot of the held instruments for the
    /// coming [`Engine::decide`] ([`Engine::set_lot_decisions`]), in instrument order.
    lot_decisions: Vec<(Instrument, Box<[LotDecision]>, bool)>,
    /// With [`AddBuy::Lots`]: the Exit term of each lot of a pending SELL, by the order's id.
    lot_terms: BTreeMap<u64, Box<[(u16, u8)]>>,
}

/// What the caller judged of one lot of a held instrument ([`Engine::set_lot_decisions`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LotDecision {
    /// The lot's number.
    pub lot: u16,
    /// The Exit holds for this lot.
    pub exit: bool,
    /// Which operand of the Exit held (carried on the lot's `EXIT_ALL`, as `exit_term` is).
    pub exit_term: u8,
}

/// What the tax needs to know (costs.md §4), kept apart from the positions so that a run
/// without `withholding_tax` carries and does nothing more.
#[derive(Clone, Default)]
struct TaxLedger {
    /// Per settlement year, the realized gain and the tax withheld so far.
    years: Vec<YearTax>,
    /// Per held instrument, the average acquisition cost per share: the BUYs' prices and
    /// commissions averaged over the shares held (a withholding account's moving average).
    basis: BTreeMap<Instrument, Decimal>,
}

impl TaxLedger {
    /// A BUY of `bought` shares costing `cost` (commission included) on `held` shares.
    #[inline(never)]
    fn bought(
        &mut self,
        instrument: Instrument,
        held: u64,
        bought: u64,
        cost: Decimal,
    ) -> Result<(), EngineError> {
        let basis = self.basis.entry(instrument).or_insert(Decimal::ZERO);
        *basis = checked(
            basis
                .checked_mul(Decimal::from(held))
                .and_then(|v| v.checked_add(cost))
                .and_then(|v| v.checked_div(Decimal::from(held + bought))),
        )?;
        Ok(())
    }

    /// The tax of a SELL of `sold` shares for `proceeds` (after the commission) settling in
    /// `year`; the instrument's basis is dropped when nothing is left.
    #[inline(never)]
    fn sold(
        &mut self,
        instrument: Instrument,
        year: i32,
        sold: u64,
        all: bool,
        proceeds: Decimal,
    ) -> Result<Decimal, EngineError> {
        let basis = self.basis.get(&instrument).copied().unwrap_or_default();
        if all {
            self.basis.remove(&instrument);
        }
        let spent = checked(Decimal::from(sold).checked_mul(basis))?;
        self.withhold(year, proceeds - spent)
    }

    /// A conversion of `before` shares (ratio `p`/`q` new per old) that pays `cash_in_lieu`
    /// for a fraction `rest`/`p` of an old share's worth and leaves `after` whole shares: the
    /// fraction is a sale (its tax is returned) and the shares left carry the rest of the
    /// cost, restated per new share.
    #[inline(never)]
    fn converted(
        &mut self,
        instrument: Instrument,
        year: i32,
        conversion: (u128, u128),
        (before, after, rest): (u64, u64, u64),
        cash_in_lieu: Decimal,
    ) -> Result<Decimal, EngineError> {
        let (p, q) = conversion;
        let basis = self.basis.get(&instrument).copied().unwrap_or_default();
        let mut tax = Decimal::ZERO;
        let mut kept = checked(
            basis
                .checked_mul(Decimal::from(q as u64))
                .and_then(|v| v.checked_div(Decimal::from(p as u64))),
        )?;
        if rest != 0 {
            let spent = checked(
                basis
                    .checked_mul(Decimal::from(rest))
                    .and_then(|v| v.checked_div(Decimal::from(p as u64))),
            )?;
            tax = self.withhold(year, cash_in_lieu - spent)?;
            if after > 0 {
                kept = checked(
                    basis
                        .checked_mul(Decimal::from(before))
                        .and_then(|v| v.checked_sub(spent))
                        .and_then(|v| v.checked_div(Decimal::from(after))),
                )?;
            }
        }
        if after == 0 {
            self.basis.remove(&instrument);
        } else {
            self.basis.insert(instrument, kept);
        }
        Ok(tax)
    }

    /// The tax to withhold from a sale settling in `year` that realizes `gain` (negative for
    /// a loss): the year's tax on its realized total less what was withheld already, so a
    /// loss refunds up to the tax withheld that year (costs.md §4.2).
    fn withhold(&mut self, year: i32, gain: Decimal) -> Result<Decimal, EngineError> {
        let k = match self.years.iter().position(|y| y.year == year) {
            Some(k) => k,
            None => {
                self.years.push(YearTax {
                    year,
                    realized: Decimal::ZERO,
                    withheld: Decimal::ZERO,
                });
                self.years.len() - 1
            }
        };
        let y = &mut self.years[k];
        y.realized = checked(y.realized.checked_add(gain))?;
        let gain = y.realized.max(Decimal::ZERO);
        let owed = checked(gain.checked_mul(INCOME_TAX_RATE).and_then(|v| {
            v.floor()
                .checked_add((gain.checked_mul(RESIDENT_TAX_RATE)?).floor())
        }))?;
        let tax = owed - y.withheld;
        y.withheld = owed;
        Ok(tax)
    }
}

#[derive(Clone, Copy)]
struct YearTax {
    year: i32,
    realized: Decimal,
    withheld: Decimal,
}

impl Engine {
    /// A run with `initial_cash` (> 0), the given costs (finite, non-negative, slippage
    /// below 10,000 bps, commission rate below 1) and the trading unit (shares per lot).
    pub fn new(initial_cash: Decimal, costs: Costs, unit: u64) -> Result<Engine, EngineError> {
        if initial_cash <= Decimal::ZERO {
            return Err(EngineError::InitialCashInvalid);
        }
        let valid = |v: f64, limit: f64| v.is_finite() && (0.0..limit).contains(&v);
        if !valid(costs.commission_rate, 1.0) || !valid(costs.slippage_bps, 10_000.0) || unit == 0 {
            return Err(EngineError::CostModelUnsupported);
        }
        let slip = checked(decimal(costs.slippage_bps)?.checked_div(Decimal::from(10_000)))?;
        let commission = decimal(costs.commission_rate)?;
        let lot_factor =
            float(Decimal::from(unit) * (Decimal::ONE + slip) * (Decimal::ONE + commission));
        Ok(Engine {
            unit,
            units: HashMap::new(),
            volume_records: false,
            commission,
            fees: Fees::Rate,
            slip,
            cash: initial_cash,
            cash_float: float(initial_cash),
            lot_factor,
            afford_factor: lot_factor,
            preselect_lots: 1,
            positions: BTreeMap::new(),
            pending: Vec::new(),
            last_order_id: 0,
            slots: Vec::new(),
            sells: Vec::new(),
            buys: Vec::new(),
            spare: Vec::new(),
            instruments: Vec::new(),
            opens: Vec::new(),
            per_share: Vec::new(),
            snapshots: BTreeMap::new(),
            allocation: Allocation::default(),
            lots: Vec::new(),
            sizing: Sizing::default(),
            proceeds: Proceeds::default(),
            margin: None,
            sell_bound: 0.0,
            planned: Vec::new(),
            ranked: Vec::new(),
            withheld: Vec::new(),
            tax: costs.withholding_tax.then(Box::default),
            gate: None,
            halted: Vec::new(),
            lot_decisions: Vec::new(),
            lot_terms: BTreeMap::new(),
        })
    }

    /// Whether the engine withholds tax (`Costs::withholding_tax`).
    pub fn withholds(&self) -> bool {
        self.tax.is_some()
    }

    /// The engine deciding the BUYs' lots as `sizing` says.
    /// Records how the session's volume bounded each BUY ([`Opening::volume_limits`]); off,
    /// the engine does not make the records.
    pub fn with_volume_records(mut self, on: bool) -> Engine {
        self.volume_records = on;
        self
    }

    /// Whether the openings record the volume bound ([`Engine::with_volume_records`]).
    pub fn records_volume(&self) -> bool {
        self.volume_records
    }

    /// The run with the trading unit (shares per lot, > 0) of the instruments that do not
    /// trade in the run's unit; an instrument not named keeps the run's unit. A unit holds
    /// for the whole run. Without a named instrument the run is the one [`Engine::new`] gives.
    pub fn with_units(
        mut self,
        units: impl IntoIterator<Item = (Instrument, u64)>,
    ) -> Result<Engine, EngineError> {
        for (instrument, unit) in units {
            if unit == 0 {
                return Err(EngineError::CostModelUnsupported);
            }
            if unit != self.unit {
                self.units.insert(instrument, unit);
            }
        }
        Ok(self)
    }

    /// The trading unit of `instrument` (shares per lot).
    #[inline]
    pub fn unit_of(&self, instrument: Instrument) -> u64 {
        if self.units.is_empty() {
            return self.unit;
        }
        self.units.get(&instrument).copied().unwrap_or(self.unit)
    }

    /// Whether an instrument trades in another unit than the run's ([`Engine::with_units`]).
    #[inline]
    pub fn has_units(&self) -> bool {
        !self.units.is_empty()
    }

    /// The unit of `instrument` over the run's unit: what its price is multiplied by for the
    /// float comparisons made per unit price of the run's unit
    /// ([`Engine::affordability_bounds`], [`Engine::clearly_affordable`]). Exactly 1 for an
    /// instrument in the run's unit.
    #[inline]
    pub fn unit_scale(&self, instrument: Instrument) -> f64 {
        if self.units.is_empty() {
            return 1.0;
        }
        match self.units.get(&instrument) {
            Some(&unit) => unit as f64 / self.unit as f64,
            None => 1.0,
        }
    }

    pub fn with_sizing(mut self, sizing: Sizing) -> Engine {
        self.sizing = sizing;
        self
    }

    /// The run in `account`. When a SELL's cash buys ([`Proceeds`]) matters to the sizing at
    /// D only ([`Sizing::AtDecision`]): the open's own sizing already has the SELLs' cash.
    ///
    /// A margin account ([`Funding::Margin`]) sizes D's BUYs from what the margin can
    /// still open at D whatever `proceeds` says, and holds one position per instrument
    /// (not [`AddBuy::Lots`]). Given before the first open.
    pub fn with_account(mut self, account: Account) -> Engine {
        self.proceeds = account.proceeds;
        self.margin = match account.funding {
            Funding::Cash => None,
            Funding::Margin(terms) => {
                self.proceeds = Proceeds::NextDecision;
                let power = match checked(self.cash.checked_div(terms.rate)) {
                    Ok(room) if self.cash >= terms.min_margin => {
                        let capped = terms
                            .max_leverage
                            .and_then(|leverage| self.cash.checked_mul(leverage))
                            .map_or(room, |cap| room.min(cap));
                        float(capped)
                    }
                    _ => 0.0,
                };
                Some(Box::new(MarginBook {
                    terms,
                    owed: BTreeMap::new(),
                    session: Date(i32::MIN / 2),
                    call: None,
                    power,
                }))
            }
        };
        self
    }

    /// Whether the run is a margin account's ([`Funding::Margin`]).
    pub fn on_margin(&self) -> bool {
        self.margin.is_some()
    }

    /// Whether a margin call stands: no position is opened, and every position is closed
    /// at the open of the third session after the close that fell below the maintenance
    /// rate.
    pub fn margin_called(&self) -> bool {
        self.margin
            .as_deref()
            .is_some_and(|book| book.call.is_some())
    }

    /// A margin account's margin and what its positions owe, as of the latest open and
    /// closes: the margin is the cash paid in and realized (the cash and what is owed),
    /// less the positions' losses at their latest closes (a gain counts nothing) and the
    /// interest so far. `None` for a cash account.
    pub fn margin(&self) -> Result<Option<(Decimal, Decimal)>, EngineError> {
        match self.margin.as_deref() {
            Some(book) => self.margin_state(book).map(Some),
            None => Ok(None),
        }
    }

    fn margin_state(&self, book: &MarginBook) -> Result<(Decimal, Decimal), EngineError> {
        let (mut owed, mut loss, mut interest) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
        for (instrument, tranches) in &book.owed {
            let mut of = Decimal::ZERO;
            for tranche in tranches {
                of = checked(of.checked_add(tranche.gross))?;
                interest = checked(interest.checked_add(book.interest(tranche, book.session)?))?;
            }
            owed = checked(owed.checked_add(of))?;
            if let Some(position) = self.positions.get(instrument) {
                let value = checked(Decimal::from(position.quantity).checked_mul(position.mark()))?;
                if value < of {
                    loss = checked(loss.checked_add(of - value))?;
                }
            }
        }
        let margin = checked(
            self.cash
                .checked_add(owed)
                .and_then(|v| v.checked_sub(loss))
                .and_then(|v| v.checked_sub(interest)),
        )?;
        Ok((margin, owed))
    }

    /// What the account's BUYs are paid from: a cash account's cash; a margin account's
    /// room, the margin over the rate less what the positions owe (0 under a margin call
    /// or below the least margin).
    fn budget(&self) -> Result<Decimal, EngineError> {
        let Some(book) = self.margin.as_deref() else {
            return Ok(self.cash);
        };
        if book.call.is_some() {
            return Ok(Decimal::ZERO);
        }
        let (margin, owed) = self.margin_state(book)?;
        if margin < book.terms.min_margin {
            return Ok(Decimal::ZERO);
        }
        let mut most = checked(margin.checked_div(book.terms.rate))?;
        if let Some(leverage) = book.terms.max_leverage {
            most = most.min(checked(margin.checked_mul(leverage))?);
        }
        Ok((most - owed).max(Decimal::ZERO))
    }

    /// At a close of a margin account: the margin call's state, and the room as a float.
    fn margin_close(&mut self) -> Result<(), EngineError> {
        let Some(book) = self.margin.as_deref() else {
            return Ok(());
        };
        let call = if self.positions.is_empty() {
            None
        } else {
            match book.call {
                Some(closes) => Some(closes.saturating_sub(1)),
                None => {
                    let (margin, owed) = self.margin_state(book)?;
                    let least = checked(owed.checked_mul(book.terms.maintenance))?;
                    (margin < least).then_some(MARGIN_CALL_CLOSES)
                }
            }
        };
        if let Some(book) = self.margin.as_deref_mut() {
            book.call = call;
        }
        let power = float(self.budget()?);
        if let Some(book) = self.margin.as_deref_mut() {
            book.power = power;
        }
        Ok(())
    }

    /// Why a margin account closes its position of `instrument` at the decision of
    /// `session`: the margin call is due, or the next session is the last before the end of
    /// the term (nominally: the calendar's holidays are not known here).
    fn margin_exit(&self, instrument: Instrument, session: Date) -> Option<Submission> {
        let book = self.margin.as_deref()?;
        if !self.positions.contains_key(&instrument) {
            return None;
        }
        if book.call == Some(0) {
            return Some(Submission::ExitMarginCall);
        }
        let first = book.owed.get(&instrument)?.first()?;
        let end = months_after(first.entry, book.terms.term_months);
        (next_nominal_session(next_nominal_session(session)) >= end)
            .then_some(Submission::ExitMarginTerm)
    }

    /// The cash the pre-selection at D compares a lot with: the cash, and with
    /// [`Proceeds::SameMorning`] the most the day's SELLs can bring (every holding at its
    /// latest close). The sizing then counts only the SELLs the decision makes
    /// ([`Engine::sizing_cash`]).
    #[inline]
    fn preselect_cash(&self) -> f64 {
        match &self.margin {
            None => self.cash_float + self.sell_bound,
            Some(book) => book.power,
        }
    }

    /// What the SELLs of `candidates` (the Exits and the first stages) are expected to
    /// bring at the open: the shares sold at the latest closes, net of the costs.
    /// `apart`: without the SELLs of the instruments the day also buys.
    fn expected_proceeds(
        &self,
        candidates: &[Candidate],
        apart: bool,
    ) -> Result<Decimal, EngineError> {
        let one = Decimal::ONE;
        let mut cash = Decimal::ZERO;
        for c in candidates.iter() {
            let Some(position) = self.positions.get(&c.instrument) else {
                continue;
            };
            let sold = if c.sells_all() {
                position.quantity
            } else if c.exit1
                && position.stage < self.stage_count()
                && self.first_stage(c.instrument, position) > 0
            {
                if apart && c.buy_rank.is_some() {
                    continue;
                }
                self.first_stage(c.instrument, position)
            } else {
                continue;
            };
            let price = checked(position.mark().checked_mul(one - self.slip))?;
            let gross = checked(Decimal::from(sold).checked_mul(price))?;
            let fee = self.fee(gross)?;
            cash = checked(cash.checked_add(gross - fee))?;
        }
        Ok(cash)
    }

    /// [`Proceeds::SameMorning`]: whether the pre-selected lots of `instrument` at `price`
    /// (the latest close) cost more than `cash`, the cash the day's BUYs are sized from.
    /// The pre-selection let the BUY through on the most the SELLs could bring
    /// ([`Engine::preselect_cash`]); this is its exact form.
    fn beyond_preselection(
        &self,
        instrument: Instrument,
        price: f64,
        cash: Decimal,
    ) -> Result<bool, EngineError> {
        if !(1e-6..=1e12).contains(&price) {
            return Ok(false);
        }
        let cost = checked(
            self.unit_cost(instrument, decimal(price)?)?
                .checked_mul(Decimal::from(self.preselect_lots)),
        )?;
        Ok(cost > cash)
    }

    /// The cash D's BUYs are sized from: D's cash, and with [`Proceeds::SameMorning`] what
    /// D's SELLs are expected to bring.
    fn sizing_cash(&self, candidates: &[Candidate]) -> Result<Decimal, EngineError> {
        match self.proceeds {
            Proceeds::NextDecision => self.budget(),
            Proceeds::SameMorning => checked(
                self.cash
                    .checked_add(self.expected_proceeds(candidates, true)?),
            ),
        }
    }

    /// The shares the first stage sells of `position`: whole lots, the share of the lots of
    /// its first BUY being the allocation's `exit1_ratio` (a half without it), and at most
    /// what leaves one lot ([`stage_lots`]).
    fn first_stage(&self, instrument: Instrument, position: &Position) -> u64 {
        let unit = self.unit_of(instrument);
        stage_lots(
            position.entered / unit,
            position.quantity / unit,
            self.allocation.stage_ratio(position.stage),
        ) * unit
    }

    /// The share of the lots of the first BUY that stage `stage` (0 for the first) sells
    /// (`None`: a half).
    pub fn stage_ratio(&self, stage: u8) -> Option<f64> {
        self.allocation.stage_ratio(stage)
    }

    /// The stages of the Exit (1 to 4).
    pub fn stage_count(&self) -> u8 {
        self.allocation.exit_stages.clamp(1, 4)
    }

    /// The engine with an [`Allocation`] (checked by the caller: `max_positions` ≥ 1,
    /// `exit1_ratio` in (0, 1)).
    pub fn with_allocation(mut self, allocation: Allocation) -> Engine {
        self.allocation = allocation;
        self
    }

    /// The engine whose pre-selection at D ([`Engine::affordable`]) needs the cash to buy
    /// `lots` lots, not one (the Settings' `minimum_purchasable_lots`, quantity-engine.md
    /// §4.1). Sizing still buys the most lots the cash allows.
    pub fn with_preselect_lots(mut self, lots: u64) -> Engine {
        self.preselect_lots = lots.max(1);
        self
    }

    /// The engine of a practice: a person chooses, among the day's new BUYs, those that go
    /// on to the allocation of [`Engine::limit_buys`] (docs/spec/practice.md). Without a
    /// gate nothing changes.
    pub fn with_gate(mut self, gate: GateHandle) -> Engine {
        self.gate = Some(gate);
        self
    }

    /// The engine that submits no BUY at the decisions of `days`: a SELL is decided as on any
    /// other day, the BUYs of the day's candidates are left out, and a pending BUY order of
    /// the day is cancelled as on any day whose decision does not renew it. The caller
    /// names the days (a run that stopped at one and was given the day as input); without
    /// days nothing changes.
    pub fn with_halted_buys(mut self, mut days: Vec<Date>) -> Engine {
        days.sort_unstable();
        days.dedup();
        self.halted = days;
        self
    }

    /// Whether the decision at D of `session` submits no BUY ([`Engine::with_halted_buys`]).
    pub fn buys_halted(&self, session: Date) -> bool {
        !self.halted.is_empty() && self.halted.binary_search(&session).is_ok()
    }

    /// Keeps the BUYs of `candidates` (in instrument order) that the allocation lets the
    /// decision at D submit (quantity-engine.md §4.8), choosing at D so that the day's
    /// orders are known before the open. With `max_positions`: no BUY of a held instrument;
    /// of the new BUYs in purchase order, at most the free slots (held instruments whose
    /// Exit holds that day free theirs), passing over one whose lot at its latest close
    /// `close` (the session S) costs more than an even share of the cash expected at the
    /// open (the cash plus the day's SELLs at the latest closes): the next one takes its slot. The kept ranks are renumbered 1,
    /// 2, … in the same order. Returns the instruments whose BUY was withheld and why, in
    /// instrument order. Without a limit nothing changes. A caller applies it before
    /// [`Engine::decide`]. With [`Sizing::AtDecision`] it also decides the lots of the BUYs
    /// it keeps ([`Engine::size_buys`]).
    ///
    /// With a gate ([`Engine::with_gate`]) the person first chooses among the new BUYs of
    /// `candidates`: the ones passed over or not asked about are withheld
    /// ([`Withheld::Passed`], [`Withheld::Unasked`]), the others are renumbered from 1 and
    /// then limited as above. `session` is D.
    pub fn limit_buys(
        &mut self,
        session: Date,
        candidates: &mut [Candidate],
        close: impl Fn(Instrument) -> f64,
    ) -> Result<Vec<(Instrument, Withheld)>, EngineError> {
        let Some(gate) = self.gate.clone() else {
            return self.allocate_buys(candidates, close);
        };
        let mut withheld = self.ask_gate(&gate, session, candidates, &close)?;
        withheld.extend(self.allocate_buys(candidates, &close)?);
        withheld.sort_unstable_by_key(|&(i, _)| i);
        Ok(withheld)
    }

    /// The person's choice among the new BUYs of `candidates` (not held, not sold in full):
    /// the BUYs not kept lose their rank, the others are renumbered with the held
    /// instruments' adds in purchase order. Returns the BUYs withheld. Nothing is asked when
    /// there is no new BUY.
    fn ask_gate(
        &mut self,
        gate: &GateHandle,
        session: Date,
        candidates: &mut [Candidate],
        close: &impl Fn(Instrument) -> f64,
    ) -> Result<Vec<(Instrument, Withheld)>, EngineError> {
        let mut asked: Vec<(u32, usize)> = candidates
            .iter()
            .enumerate()
            .filter_map(|(k, c)| {
                let rank = c.buy_rank?;
                (!self.positions.contains_key(&c.instrument) && !c.sells_all()).then_some((rank, k))
            })
            .collect();
        if asked.is_empty() {
            return Ok(Vec::new());
        }
        asked.sort_unstable();
        let list: Vec<GateCandidate> = asked
            .iter()
            .map(|&(rank, k)| {
                let instrument = candidates[k].instrument;
                let price = close(instrument);
                let lot_cost = (1e-6..=1e12)
                    .contains(&price)
                    .then(|| {
                        decimal(price)
                            .and_then(|price| self.unit_cost(instrument, price))
                            .ok()
                    })
                    .flatten();
                GateCandidate {
                    instrument,
                    rank,
                    lot_cost,
                }
            })
            .collect();
        let day = GateDay {
            decision: session,
            cash: self.cash,
            free_slots: self.free_slots(candidates),
            holdings: self.positions.len(),
            selling: candidates
                .iter()
                .filter(|c| c.sells_all() && self.positions.contains_key(&c.instrument))
                .map(|c| c.instrument)
                .collect(),
        };
        let answer = gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .answer(&day, &list);
        let choices = match answer {
            GateAnswer::Pending => return Err(EngineError::DecisionPending { decision: session }),
            GateAnswer::Choices(choices) if choices.len() == list.len() => choices,
            GateAnswer::Choices(_) => {
                return Err(EngineError::GateAnswerInvalid { decision: session });
            }
        };
        let mut withheld = Vec::new();
        for (&(_, k), choice) in asked.iter().zip(choices) {
            let why = match choice {
                Choice::Buy => continue,
                Choice::Pass => Withheld::Passed,
                Choice::Unasked => Withheld::Unasked,
            };
            candidates[k].buy_rank = None;
            withheld.push((candidates[k].instrument, why));
        }
        if withheld.is_empty() {
            return Ok(withheld);
        }
        // The kept BUYs, with the held instruments' adds, in the day's purchase order.
        let mut kept: Vec<(u32, usize)> = candidates
            .iter()
            .enumerate()
            .filter_map(|(k, c)| c.buy_rank.map(|rank| (rank, k)))
            .collect();
        kept.sort_unstable();
        for (rank, (_, k)) in kept.into_iter().enumerate() {
            candidates[k].buy_rank = Some(rank as u32 + 1);
        }
        Ok(withheld)
    }

    fn allocate_buys(
        &mut self,
        candidates: &mut [Candidate],
        close: impl Fn(Instrument) -> f64,
    ) -> Result<Vec<(Instrument, Withheld)>, EngineError> {
        if let Sizing::AtDecision(hold) = self.sizing {
            return self.size_buys(candidates, close, hold);
        }
        if !matches!(self.fees, Fees::Rate) {
            // A commission by the order's gross is sized at D only.
            return Err(EngineError::CostModelUnsupported);
        }
        if self.allocation.is_explicit() || self.allocation.position_budget.is_some() {
            return Err(EngineError::HoldingRuleUnsupported);
        }
        let Some(free) = self.free_slots(candidates) else {
            return Ok(Vec::new());
        };
        let mut ranked: Vec<(u32, usize)> = candidates
            .iter()
            .enumerate()
            .filter_map(|(k, c)| c.buy_rank.map(|rank| (rank, k)))
            .collect();
        ranked.sort_unstable();
        let mut withheld = Vec::new();
        // The new BUYs in purchase order, with the cost of one lot and the most lots under
        // the cap at the latest close (`None` when the close is not a price).
        let mut new: Vec<(usize, Option<(Decimal, u64)>)> = Vec::new();
        for (_, k) in ranked {
            let c = &candidates[k];
            if self.positions.contains_key(&c.instrument) || c.sells_all() {
                withheld.push((k, Withheld::Slots));
                continue;
            }
            let price = close(c.instrument);
            let lot = if (1e-6..=1e12).contains(&price) {
                let price = decimal(price)?;
                let cost = self.unit_cost(c.instrument, price)?;
                let cap = u64::MAX;
                Some((cost, cap))
            } else {
                None
            };
            new.push((k, lot));
        }
        // The cash at the open: the cash and the day's SELLs (the Exits and the first
        // stages) at the latest closes, net of the costs.
        let cash = checked(
            self.budget()?
                .checked_add(self.expected_proceeds(candidates, false)?),
        )?;
        // The largest k ≤ the free slots for which k BUYs each buy a lot from cash / k: the
        // count whose lot is within the share, from the lots' costs in ascending order.
        let eligible = |lot: &Option<(Decimal, u64)>, share: Decimal| {
            lot.is_some_and(|(cost, cap)| cost <= share && cap >= 1)
        };
        let mut costs: Vec<Decimal> = new
            .iter()
            .filter_map(|(_, lot)| lot.filter(|&(_, cap)| cap >= 1).map(|(cost, _)| cost))
            .collect();
        least_sorted(&mut costs, free);
        let mut k = free.min(costs.len());
        while k > 0 {
            let share = checked(cash.checked_div(Decimal::from(k as u64)))?;
            if costs.partition_point(|&cost| cost <= share) >= k {
                break;
            }
            k -= 1;
        }
        let share = if k > 0 {
            checked(cash.checked_div(Decimal::from(k as u64)))?
        } else {
            Decimal::ZERO
        };
        let mut kept = 0;
        for (index, lot) in &new {
            if kept < k && eligible(lot, share) {
                kept += 1;
                candidates[*index].buy_rank = Some(kept as u32);
            } else if kept < k || k < free {
                // Passed over: its lot is beyond the share and the next one
                // takes its slot, or one more BUY would make the share too small for k + 1.
                withheld.push((*index, Withheld::Share));
            } else {
                withheld.push((*index, Withheld::Slots));
            }
        }
        let mut out: Vec<(Instrument, Withheld)> = withheld
            .into_iter()
            .map(|(index, why)| {
                candidates[index].buy_rank = None;
                (candidates[index].instrument, why)
            })
            .collect();
        out.sort_unstable_by_key(|&(i, _)| i);
        Ok(out)
    }

    /// [`Engine::limit_buys`] with [`Sizing::AtDecision`]: the BUYs of `candidates` in
    /// purchase order, each lot costing what `hold` holds for one unit at its latest close
    /// `close`, bought from D's cash alone (the day's SELLs are
    /// not counted: their proceeds come after the open). Without `max_positions`, each BUY
    /// gets the most lots the cash left by the earlier ones buys, and one that buys none is
    /// withheld ([`Withheld::Cash`]). With it, the BUYs are chosen as at the open (the
    /// largest k ≤ the free slots whose lots are within cash / k) and their lots spread as
    /// at the open. The kept BUYs are ranked 1, 2, … again and their lots kept for
    /// [`Engine::decide`].
    fn size_buys(
        &mut self,
        candidates: &mut [Candidate],
        close: impl Fn(Instrument) -> f64,
        hold: BuyHold,
    ) -> Result<Vec<(Instrument, Withheld)>, EngineError> {
        if self.allocation.is_explicit() {
            return self.size_buys_explicit(candidates, close, hold);
        }
        self.planned.clear();
        let free = self.free_slots(candidates);
        // The most one BUY spends (quantity-engine.md §4.8b); a held instrument is then not bought
        // again, as under a limit.
        let budget = self.allocation.position_budget.map(Decimal::from);
        let one = Decimal::ONE;
        let ranked = purchase_order(candidates, &mut self.ranked);
        // Per candidate: why its BUY is withheld (`None`: not withheld), so that the withheld
        // come out in instrument order without sorting them.
        let mut withheld = std::mem::take(&mut self.withheld);
        withheld.clear();
        withheld.resize(candidates.len(), None);
        // The BUYs to size in purchase order, with the cost of one lot at the upper limit
        // and the most lots under the cap at the close (`None` when the close is no price).
        let mut new: Vec<(usize, Option<SizedLot>)> = Vec::new();
        let mut kept: Vec<(usize, u64)> = Vec::new();
        // Without a limit, each BUY is sized here from the cash the earlier ones left; a lot
        // clearly beyond it by the float comparison is withheld without the decimal sizing
        // (most of a day's BUYs once the cash is spent).
        let cash = self.sizing_cash(candidates)?;
        let same_morning = self.proceeds == Proceeds::SameMorning;
        let mut left = cash;
        let mut left_float = if same_morning || self.margin.is_some() {
            float(cash)
        } else {
            self.cash_float
        };
        let hold_factor = self.unit as f64 * (1.0 + float(self.commission));
        // The BUYs withheld.
        let mut count = 0;
        for &k in ranked.iter() {
            let c = &candidates[k];
            if same_morning && self.beyond_preselection(c.instrument, close(c.instrument), cash)? {
                withheld[k] = Some(Withheld::Cash);
                count += 1;
                continue;
            }
            if (free.is_some() || budget.is_some())
                && (c.sells_all() || self.positions.contains_key(&c.instrument))
            {
                withheld[k] = Some(Withheld::Slots);
                count += 1;
                continue;
            }
            let price = close(c.instrument);
            let hold_factor = hold_factor * self.unit_scale(c.instrument);
            if let Some(budget) = budget {
                // A lot beyond the budget by the float comparison (the tolerance keeps the
                // borderline for the decimal sizing below).
                let budget = float(budget) * (1.0 + 1e-9);
                if (1e-6..=1e12).contains(&price)
                    && (price * hold_factor > budget
                        || match hold {
                            BuyHold::UpperLimit => upper_limit_float(price),
                        } * hold_factor
                            > budget)
                {
                    withheld[k] = Some(Withheld::Share);
                    count += 1;
                    continue;
                }
            }
            if free.is_none() {
                // The hold per share is above the price, so a lot beyond the cash at the
                // price is beyond it at the hold (most BUYs once the cash is spent).
                let beyond = |per_share: f64| per_share * hold_factor > left_float * (1.0 + 1e-9);
                if !(1e-6..=1e12).contains(&price)
                    || beyond(price)
                    || beyond(match hold {
                        BuyHold::UpperLimit => upper_limit_float(price),
                    })
                {
                    withheld[k] = Some(Withheld::Cash);
                    count += 1;
                    continue;
                }
            }
            let lot = if (1e-6..=1e12).contains(&price) {
                let price = decimal(price)?;
                let per_share = match hold {
                    BuyHold::UpperLimit => upper_limit(price)?,
                };
                // The gross of one lot at the hold, for a commission by the order's gross
                // (zero for a rate, which needs none).
                let (cost, gross) = if matches!(self.fees, Fees::Rate) {
                    let cost = checked(
                        Decimal::from(self.unit_of(c.instrument))
                            .checked_mul(per_share)
                            .and_then(|v| v.checked_mul(one + self.commission)),
                    )?;
                    (cost, Decimal::ZERO)
                } else {
                    let gross =
                        checked(Decimal::from(self.unit_of(c.instrument)).checked_mul(per_share))?;
                    (checked(gross.checked_add(self.fee(gross)?))?, gross)
                };
                let cap = match budget {
                    None => u64::MAX,
                    Some(budget) if matches!(self.fees, Fees::Rate) => floor_div(budget, cost)?,
                    Some(budget) => self.lots_within(budget, gross)?,
                };
                Some((cost, cap, gross))
            } else {
                None
            };
            if free.is_none() {
                let (cost, cap, gross) = lot.expect("a price checked above");
                if cap == 0 {
                    // One lot costs more than the budget.
                    withheld[k] = Some(Withheld::Share);
                    count += 1;
                    continue;
                }
                let lots = if matches!(self.fees, Fees::Rate) {
                    floor_div(left, cost)?
                } else {
                    self.lots_within(left, gross)?
                }
                .min(cap);
                if lots == 0 {
                    withheld[k] = Some(Withheld::Cash);
                    count += 1;
                    continue;
                }
                let spent = if matches!(self.fees, Fees::Rate) {
                    checked(Decimal::from(lots).checked_mul(cost))?
                } else {
                    self.order_total(gross, lots)?
                };
                left = checked(left.checked_sub(spent))?;
                left_float = float(left);
                kept.push((k, lots));
                continue;
            }
            new.push((k, lot));
        }
        match free {
            None => {}
            Some(free) => {
                let mut costs: Vec<Decimal> = new
                    .iter()
                    .filter_map(|(_, lot)| {
                        lot.filter(|&(_, cap, _)| cap >= 1).map(|(cost, _, _)| cost)
                    })
                    .collect();
                least_sorted(&mut costs, free);
                let mut k = free.min(costs.len());
                while k > 0 {
                    let share = checked(cash.checked_div(Decimal::from(k as u64)))?;
                    if costs.partition_point(|&cost| cost <= share) >= k {
                        break;
                    }
                    k -= 1;
                }
                let share = if k > 0 {
                    checked(cash.checked_div(Decimal::from(k as u64)))?
                } else {
                    Decimal::ZERO
                };
                let mut chosen: Vec<(usize, Decimal, u64, Decimal)> = Vec::new();
                for &(index, lot) in &new {
                    match lot {
                        Some((cost, cap, gross))
                            if chosen.len() < k && cost <= share && cap >= 1 =>
                        {
                            chosen.push((index, cost, cap, gross));
                        }
                        // As in the open's allocation: passed over, or one too many.
                        _ if chosen.len() < k || k < free => {
                            withheld[index] = Some(Withheld::Share);
                            count += 1;
                        }
                        _ => {
                            withheld[index] = Some(Withheld::Slots);
                            count += 1;
                        }
                    }
                }
                let costs: Vec<Decimal> = chosen.iter().map(|&(_, cost, _, _)| cost).collect();
                let caps: Vec<u64> = chosen.iter().map(|&(_, _, cap, _)| cap).collect();
                let mut lots = Vec::new();
                if matches!(self.fees, Fees::Rate) {
                    spread(cash, &costs, &caps, &mut lots)?;
                } else {
                    let grosses: Vec<Decimal> = chosen.iter().map(|&(_, _, _, g)| g).collect();
                    self.spread_fees(cash, &grosses, &caps, &mut lots)?;
                }
                kept.extend(
                    chosen
                        .iter()
                        .zip(lots)
                        .map(|(&(index, _, _, _), n)| (index, n)),
                );
            }
        }
        for (rank, &(index, lots)) in kept.iter().enumerate() {
            candidates[index].buy_rank = Some(rank as u32 + 1);
            let instrument = candidates[index].instrument;
            self.planned.push((instrument, lots, close(instrument)));
        }
        self.planned.sort_unstable_by_key(|&(i, _, _)| i);
        self.ranked = ranked;
        let mut out = Vec::with_capacity(count);
        for (c, why) in candidates.iter_mut().zip(&withheld) {
            if let &Some(why) = why {
                c.buy_rank = None;
                out.push((c.instrument, why));
            }
        }
        self.withheld = withheld;
        Ok(out)
    }

    /// [`Engine::size_buys`] under a run's explicit holding rule ([`Allocation::holding`]): no
    /// holding limit, `Forbid` takes the held instruments out, and the reserve is kept back from
    /// a BUY of an instrument not yet held (quantity-engine.md §4.9). A separate function so that
    /// the legacy path reads nothing of the rule per candidate.
    fn size_buys_explicit(
        &mut self,
        candidates: &mut [Candidate],
        close: impl Fn(Instrument) -> f64,
        hold: BuyHold,
    ) -> Result<Vec<(Instrument, Withheld)>, EngineError> {
        self.planned.clear();
        let free = self.free_slots(candidates);
        let one = Decimal::ONE;
        let ranked = purchase_order(candidates, &mut self.ranked);
        // Per candidate: why its BUY is withheld (`None`: not withheld), so that the withheld
        // come out in instrument order without sorting them.
        let mut withheld = std::mem::take(&mut self.withheld);
        withheld.clear();
        withheld.resize(candidates.len(), None);
        // The BUYs to size in purchase order, with the cost of one lot at the upper limit
        // and the most lots under the cap at the close (`None` when the close is no price).
        let mut new: Vec<(usize, Option<SizedLot>)> = Vec::new();
        let mut kept: Vec<(usize, u64)> = Vec::new();
        // Without a limit, each BUY is sized here from the cash the earlier ones left; a lot
        // clearly beyond it by the float comparison is withheld without the decimal sizing
        // (most of a day's BUYs once the cash is spent).
        let cash = self.sizing_cash(candidates)?;
        let same_morning = self.proceeds == Proceeds::SameMorning;
        let mut left = cash;
        let mut left_float = if same_morning || self.margin.is_some() {
            float(cash)
        } else {
            self.cash_float
        };
        let hold_factor = self.unit as f64 * (1.0 + float(self.commission));
        // A run's explicit holding rule (§4.9): `Forbid` takes the held instruments out; the
        // reserve is the cash a BUY of an instrument not yet held leaves unspent. Without
        // either the arithmetic below is the legacy one.
        let forbid = self.allocation.add_buy == Some(AddBuy::Forbid);
        let adds_lots = self.allocation.add_buy == Some(AddBuy::Lots);
        let reserve = match self.allocation.reserve_ratio {
            Some(ratio) if free.is_none() && ratio > 0.0 => {
                if !(ratio.is_finite() && ratio < 1.0) {
                    return Err(EngineError::ReserveRatioInvalid);
                }
                Some(checked(self.equity()?.checked_mul(decimal(ratio)?))?)
            }
            Some(ratio) if !(ratio.is_finite() && (0.0..1.0).contains(&ratio)) => {
                return Err(EngineError::ReserveRatioInvalid);
            }
            _ => None,
        };
        // The BUYs withheld.
        let mut count = 0;
        for &k in ranked.iter() {
            let c = &candidates[k];
            if same_morning && self.beyond_preselection(c.instrument, close(c.instrument), cash)? {
                withheld[k] = Some(Withheld::Cash);
                count += 1;
                continue;
            }
            if free.is_some() && (c.sells_all() || self.positions.contains_key(&c.instrument)) {
                withheld[k] = Some(Withheld::Slots);
                count += 1;
                continue;
            }
            // Looked up only under an explicit rule: the legacy path reads nothing more per candidate.
            let held = (forbid || reserve.is_some()) && self.positions.contains_key(&c.instrument);
            if (forbid && held)
                || (adds_lots
                    && self
                        .positions
                        .get(&c.instrument)
                        .is_some_and(|p| p.next_lot >= MAX_LOTS))
            {
                withheld[k] = Some(Withheld::Slots);
                count += 1;
                continue;
            }
            // The cash this BUY leaves unspent: the reserve, for an instrument not yet held.
            let keep = if held { None } else { reserve };
            let price = close(c.instrument);
            let hold_factor = hold_factor * self.unit_scale(c.instrument);
            if free.is_none() {
                // The hold per share is above the price, so a lot beyond the cash at the
                // price is beyond it at the hold (most BUYs once the cash is spent).
                let spendable_float = match keep {
                    None => left_float,
                    Some(keep) => left_float - float(keep),
                };
                let beyond =
                    |per_share: f64| per_share * hold_factor > spendable_float * (1.0 + 1e-9);
                if !(1e-6..=1e12).contains(&price)
                    || beyond(price)
                    || beyond(match hold {
                        BuyHold::UpperLimit => upper_limit_float(price),
                    })
                {
                    withheld[k] = Some(Withheld::Cash);
                    count += 1;
                    continue;
                }
            }
            let lot = if (1e-6..=1e12).contains(&price) {
                let price = decimal(price)?;
                let per_share = match hold {
                    BuyHold::UpperLimit => upper_limit(price)?,
                };
                // The gross of one lot at the hold, for a commission by the order's gross
                // (zero for a rate, which needs none).
                let (cost, gross) = if matches!(self.fees, Fees::Rate) {
                    let cost = checked(
                        Decimal::from(self.unit_of(c.instrument))
                            .checked_mul(per_share)
                            .and_then(|v| v.checked_mul(one + self.commission)),
                    )?;
                    (cost, Decimal::ZERO)
                } else {
                    let gross =
                        checked(Decimal::from(self.unit_of(c.instrument)).checked_mul(per_share))?;
                    (checked(gross.checked_add(self.fee(gross)?))?, gross)
                };
                let cap = u64::MAX;
                Some((cost, cap, gross))
            } else {
                None
            };
            if free.is_none() {
                let (cost, _, gross) = lot.expect("a price checked above");
                let spendable = match keep {
                    None => left,
                    Some(keep) => (left - keep).max(Decimal::ZERO),
                };
                let lots = if matches!(self.fees, Fees::Rate) {
                    floor_div(spendable, cost)?
                } else {
                    self.lots_within(spendable, gross)?
                };
                if lots == 0 {
                    withheld[k] = Some(Withheld::Cash);
                    count += 1;
                    continue;
                }
                let spent = if matches!(self.fees, Fees::Rate) {
                    checked(Decimal::from(lots).checked_mul(cost))?
                } else {
                    self.order_total(gross, lots)?
                };
                left = checked(left.checked_sub(spent))?;
                left_float = float(left);
                kept.push((k, lots));
                continue;
            }
            new.push((k, lot));
        }
        match free {
            None => {}
            Some(free) => {
                let mut costs: Vec<Decimal> = new
                    .iter()
                    .filter_map(|(_, lot)| {
                        lot.filter(|&(_, cap, _)| cap >= 1).map(|(cost, _, _)| cost)
                    })
                    .collect();
                least_sorted(&mut costs, free);
                let mut k = free.min(costs.len());
                while k > 0 {
                    let share = checked(cash.checked_div(Decimal::from(k as u64)))?;
                    if costs.partition_point(|&cost| cost <= share) >= k {
                        break;
                    }
                    k -= 1;
                }
                let share = if k > 0 {
                    checked(cash.checked_div(Decimal::from(k as u64)))?
                } else {
                    Decimal::ZERO
                };
                let mut chosen: Vec<(usize, Decimal, u64, Decimal)> = Vec::new();
                for &(index, lot) in &new {
                    match lot {
                        Some((cost, cap, gross))
                            if chosen.len() < k && cost <= share && cap >= 1 =>
                        {
                            chosen.push((index, cost, cap, gross));
                        }
                        // As in the open's allocation: passed over, or one too many.
                        _ if chosen.len() < k || k < free => {
                            withheld[index] = Some(Withheld::Share);
                            count += 1;
                        }
                        _ => {
                            withheld[index] = Some(Withheld::Slots);
                            count += 1;
                        }
                    }
                }
                let costs: Vec<Decimal> = chosen.iter().map(|&(_, cost, _, _)| cost).collect();
                let caps: Vec<u64> = chosen.iter().map(|&(_, _, cap, _)| cap).collect();
                let mut lots = Vec::new();
                if matches!(self.fees, Fees::Rate) {
                    spread(cash, &costs, &caps, &mut lots)?;
                } else {
                    let grosses: Vec<Decimal> = chosen.iter().map(|&(_, _, _, g)| g).collect();
                    self.spread_fees(cash, &grosses, &caps, &mut lots)?;
                }
                kept.extend(
                    chosen
                        .iter()
                        .zip(lots)
                        .map(|(&(index, _, _, _), n)| (index, n)),
                );
            }
        }
        for (rank, &(index, lots)) in kept.iter().enumerate() {
            candidates[index].buy_rank = Some(rank as u32 + 1);
            let instrument = candidates[index].instrument;
            self.planned.push((instrument, lots, close(instrument)));
        }
        self.planned.sort_unstable_by_key(|&(i, _, _)| i);
        self.ranked = ranked;
        let mut out = Vec::with_capacity(count);
        for (c, why) in candidates.iter_mut().zip(&withheld) {
            if let &Some(why) = why {
                c.buy_rank = None;
                out.push((c.instrument, why));
            }
        }
        self.withheld = withheld;
        Ok(out)
    }

    /// The equity: the cash and the holdings at their latest closes.
    fn equity(&self) -> Result<Decimal, EngineError> {
        let mut equity = self.cash;
        for position in self.positions.values() {
            equity = checked(equity.checked_add(checked(
                Decimal::from(position.quantity).checked_mul(position.mark()),
            )?))?;
        }
        Ok(equity)
    }

    /// With `max_positions`, the slots free for new BUYs at D: the limit less the held
    /// instruments whose Exit does not hold.
    fn free_slots(&self, candidates: &[Candidate]) -> Option<usize> {
        let limit = self.allocation.max_positions?;
        let selling = candidates
            .iter()
            .filter(|c| c.sells_all() && self.positions.contains_key(&c.instrument))
            .count();
        Some((limit as usize).saturating_sub(self.positions.len() - selling))
    }

    /// Whether [`Engine::limit_buys`] would drop a BUY of `candidates`.
    fn drops_buys(&self, candidates: &[Candidate]) -> bool {
        let Some(free) = self.free_slots(candidates) else {
            return false;
        };
        let mut ranked = 0;
        for c in candidates.iter().filter(|c| c.buy_rank.is_some()) {
            if self.positions.contains_key(&c.instrument) || c.sells_all() {
                return true;
            }
            ranked += 1;
        }
        ranked > free
    }

    /// The engine of a Strategy with snapshots: `per_share` says, per snapshot, whether its
    /// value is a price per share, which a share conversion restates as it restates the
    /// latest close (other values, such as split-adjusted prices and ratios, stay).
    pub fn with_snapshots(mut self, per_share: Vec<bool>) -> Engine {
        self.per_share = per_share;
        self
    }

    /// What a decision at D reads of the position of `instrument` (`None` unless held).
    pub fn position(&self, instrument: Instrument) -> Option<PositionContext<'_>> {
        let p = self.positions.get(&instrument)?;
        Some(PositionContext {
            bars_held: p.bars,
            entry_price: float(p.entry_price),
            first_entry_price: float(p.first_price),
            high_since_entry: p.high,
            low_since_entry: p.low,
            close_high_since_entry: p.close_high,
            lots: p.quantity / self.unit_of(instrument),
            entered_lots: p.entered / self.unit_of(instrument),
            stage: p.stage,
            snapshot: &p.snapshot,
        })
    }

    /// Sets cell `k` of the snapshot cells of the held `instrument`, which a Strategy's
    /// tracks keep after its snapshots (restated as `per_share` says). The cells before
    /// `k` that the position does not have yet are `fill`. Nothing happens unless held.
    pub fn set_cell(
        &mut self,
        instrument: Instrument,
        k: usize,
        cell: SnapshotCell,
        fill: SnapshotCell,
    ) {
        let Some(position) = self.positions.get_mut(&instrument) else {
            return;
        };
        if position.snapshot.len() <= k {
            let mut cells = std::mem::take(&mut position.snapshot).into_vec();
            cells.resize(k + 1, fill);
            position.snapshot = cells.into_boxed_slice();
        }
        position.snapshot[k] = cell;
    }

    /// Whether the run adds lots ([`AddBuy::Lots`]): the Exit and the first stage are judged per
    /// lot ([`Engine::lots`], [`Engine::set_lot_decisions`]).
    pub fn adds_lots(&self) -> bool {
        self.allocation.add_buy == Some(AddBuy::Lots)
    }

    /// What a decision at D reads of each lot of the held `instrument`, in lot order, with the
    /// lot's number ([`AddBuy::Lots`]; a run that does not add lots has one lot, the position).
    /// A lot's `entry_price` and `first_entry_price` are its own fill price.
    pub fn lots(&self, instrument: Instrument) -> Vec<(u16, PositionContext<'_>)> {
        let Some(p) = self.positions.get(&instrument) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(1 + p.later.len());
        out.push((
            p.lot,
            PositionContext {
                bars_held: p.bars,
                entry_price: float(p.entry_price),
                first_entry_price: float(p.first_price),
                high_since_entry: p.high,
                low_since_entry: p.low,
                close_high_since_entry: p.close_high,
                lots: p.first_quantity() / self.unit_of(instrument),
                entered_lots: p.first_quantity() / self.unit_of(instrument),
                stage: p.stage,
                snapshot: &p.snapshot,
            },
        ));
        for l in p.later.iter() {
            out.push((
                l.number,
                PositionContext {
                    bars_held: l.bars,
                    entry_price: float(l.price),
                    first_entry_price: float(l.price),
                    high_since_entry: l.high,
                    low_since_entry: l.low,
                    close_high_since_entry: l.close_high,
                    lots: l.quantity / self.unit_of(instrument),
                    entered_lots: l.quantity / self.unit_of(instrument),
                    stage: p.stage,
                    snapshot: &l.snapshot,
                },
            ));
        }
        out
    }

    /// What the first stage of the holding of `instrument` reads ([`AddBuy::Lots`]): the
    /// holding as one position, as without lots. Its `entry_price` is the average fill price
    /// of the lots held (by shares), its `first_entry_price`, stops, sessions held and
    /// snapshot are those of the oldest lot (the one the stage sells first), `lots` is all the
    /// lots held, `entered_lots` those of the first BUY, and `stage` the holding's.
    pub fn stage_position(&self, instrument: Instrument) -> Option<PositionContext<'_>> {
        let p = self.positions.get(&instrument)?;
        let unit = self.unit_of(instrument);
        let mut average = p.entry_price;
        if !p.later.is_empty() {
            let first = p.first_quantity();
            let cost = p.later.iter().try_fold(
                p.entry_price.checked_mul(Decimal::from(first))?,
                |sum, l| sum.checked_add(l.price.checked_mul(Decimal::from(l.quantity))?),
            );
            average = cost
                .and_then(|cost| cost.checked_div(Decimal::from(p.quantity)))
                .unwrap_or(p.entry_price);
        }
        Some(PositionContext {
            bars_held: p.bars,
            entry_price: float(average),
            first_entry_price: float(p.first_price),
            high_since_entry: p.high,
            low_since_entry: p.low,
            close_high_since_entry: p.close_high,
            lots: p.quantity / unit,
            entered_lots: p.entered / unit,
            stage: p.stage,
            snapshot: &p.snapshot,
        })
    }

    /// [`Engine::set_cell`] for lot number `lot` of the held `instrument`.
    pub fn set_lot_cell(
        &mut self,
        instrument: Instrument,
        lot: u16,
        k: usize,
        cell: SnapshotCell,
        fill: SnapshotCell,
    ) {
        let Some(position) = self.positions.get_mut(&instrument) else {
            return;
        };
        let snapshot = if position.lot == lot {
            &mut position.snapshot
        } else if let Some(l) = position.later.iter_mut().find(|l| l.number == lot) {
            &mut l.snapshot
        } else {
            return;
        };
        if snapshot.len() <= k {
            let mut cells = std::mem::take(snapshot).into_vec();
            cells.resize(k + 1, fill);
            *snapshot = cells.into_boxed_slice();
        }
        snapshot[k] = cell;
    }

    /// What the caller judged per lot of the held `instrument` for the coming
    /// [`Engine::decide`] ([`AddBuy::Lots`]): the lots whose Exit holds are what an `EXIT_ALL`
    /// sells, each lot by itself; `stage1` says the first stage holds for the holding (judged
    /// once, [`Engine::stage_position`]), which an `EXIT_STAGE1` sells from its oldest lots
    /// when no Exit holds. Taken by the next `decide`.
    pub fn set_lot_decisions(
        &mut self,
        instrument: Instrument,
        decisions: Vec<LotDecision>,
        stage1: bool,
    ) {
        let at = self
            .lot_decisions
            .binary_search_by_key(&instrument, |(i, _, _)| *i)
            .unwrap_or_else(|at| at);
        self.lot_decisions
            .insert(at, (instrument, decisions.into_boxed_slice(), stage1));
    }

    /// Gives the pending entry BUY of `instrument` that the decision of `session`
    /// submitted (`ENTRY_NEW`) the Strategy's snapshots taken at that decision; the position
    /// its fill opens keeps them. Nothing happens without such an order.
    pub fn set_snapshot(
        &mut self,
        session: Date,
        instrument: Instrument,
        cells: Box<[SnapshotCell]>,
    ) {
        if let Ok(k) = self.pending.binary_search_by_key(&instrument, |(i, _)| *i) {
            let order = self.pending[k].1;
            let adds = self.allocation.add_buy == Some(AddBuy::Lots)
                && order.submission == Submission::EntryAdd;
            if order.decision == session && (order.submission == Submission::EntryNew || adds) {
                self.snapshots.insert(order.order_id, cells);
            }
        }
    }

    pub fn cash(&self) -> Decimal {
        self.cash
    }

    /// The shares held of `instrument` and the price they are marked at (the latest known
    /// close, the average fill price before the first close), as [`Engine::valuate`] marks
    /// them; `None` unless held.
    pub fn marked(&self, instrument: Instrument) -> Option<(u64, Decimal)> {
        let p = self.positions.get(&instrument)?;
        Some((p.quantity, p.mark()))
    }

    pub fn holding(&self, instrument: Instrument) -> Option<u64> {
        self.positions.get(&instrument).map(|p| p.quantity)
    }

    pub fn pending_direction(&self, instrument: Instrument) -> Option<Direction> {
        self.pending
            .binary_search_by_key(&instrument, |(i, _)| *i)
            .ok()
            .map(|k| self.pending[k].1.direction)
    }

    /// Instruments with a pending BUY signal, in instrument order.
    pub fn pending_buys(&self) -> Vec<Instrument> {
        self.pending
            .iter()
            .filter(|(_, order)| order.direction == Direction::Buy)
            .map(|(i, _)| *i)
            .collect()
    }

    /// The pending signals, in instrument order.
    pub fn open_signals(&self) -> Vec<OpenSignal> {
        self.pending
            .iter()
            .map(|&(instrument, order)| OpenSignal {
                order_id: order.order_id,
                instrument,
                decision: order.decision,
                direction: order.direction,
                priority: order.priority,
                submission: order.submission,
            })
            .collect()
    }

    /// What [`Engine::open`] at `session` would do with `quotes`, on a copy: the run is
    /// unchanged. A Paper Trading estimates the next open's orders with the latest closes
    /// as the opens (docs/spec/trading.md).
    pub fn estimate_open(
        &self,
        session: Date,
        quotes: &impl Quotes,
    ) -> Result<Opening, EngineError> {
        self.clone().open(session, quotes)
    }

    /// Held or pending instruments, in instrument order.
    pub fn carried(&self) -> Vec<Instrument> {
        let mut out = Vec::new();
        self.carried_into(&mut out);
        out
    }

    /// [`Engine::carried`] into `out` (cleared first).
    pub fn carried_into(&self, out: &mut Vec<Instrument>) {
        out.clear();
        let mut held = self.positions.keys().copied().peekable();
        let mut pending = self.pending.iter().map(|(i, _)| *i).peekable();
        loop {
            let next = match (held.peek(), pending.peek()) {
                (Some(&h), Some(&p)) if h == p => {
                    pending.next();
                    held.next()
                }
                (Some(&h), Some(&p)) if p < h => pending.next(),
                (Some(_), _) => held.next(),
                (None, _) => pending.next(),
            };
            match next {
                Some(i) => out.push(i),
                None => return,
            }
        }
    }

    /// The pre-selection's float comparison ([`Engine::affordable_by_float`]) as numbers:
    /// the cost of the pre-selected lots per unit price, and the cash below and above
    /// which that cost is clearly affordable or clearly not.
    pub fn affordability_bounds(&self) -> (f64, f64, f64) {
        (
            self.lot_factor * self.preselect_lots as f64,
            self.preselect_cash() * (1.0 - 1e-9),
            self.preselect_cash() * (1.0 + 1e-9),
        )
    }

    /// One unit at `price × (1 + slip) × (1 + commission)`: the decimal cost of a lot.
    fn unit_cost(&self, instrument: Instrument, price: Decimal) -> Result<Decimal, EngineError> {
        let one = Decimal::ONE;
        let unit = self.unit_of(instrument);
        if !matches!(self.fees, Fees::Rate) {
            let gross = checked(
                Decimal::from(unit)
                    .checked_mul(price)
                    .and_then(|v| v.checked_mul(one + self.slip)),
            )?;
            return checked(gross.checked_add(self.fee(gross)?));
        }
        checked(
            Decimal::from(unit)
                .checked_mul(price)
                .and_then(|v| v.checked_mul(one + self.slip))
                .and_then(|v| v.checked_mul(one + self.commission)),
        )
    }

    /// The commission of one order of `gross` (costs.md §3).
    #[inline]
    fn fee(&self, gross: Decimal) -> Result<Decimal, EngineError> {
        match self.fees {
            Fees::Rate => checked(gross.checked_mul(self.commission)),
            Fees::Tiered { tiers, beyond } => Ok(Decimal::from(
                tiers
                    .iter()
                    .find(|&&(upto, _)| gross <= Decimal::from(upto))
                    .map_or(beyond, |&(_, fee)| fee),
            )),
            Fees::RateMin { rate, min } => Ok(checked(gross.checked_mul(rate))?.max(min)),
            Fees::TieredRate {
                tiers,
                rate,
                add,
                cap,
            } => match tiers
                .iter()
                .find(|&&(upto, _)| gross <= Decimal::from(upto))
            {
                Some(&(_, fee)) => Ok(Decimal::from(fee)),
                None => {
                    let by_rate = checked(gross.checked_mul(rate))?.floor();
                    let total = checked(by_rate.checked_add(Decimal::from(add)))?;
                    Ok(total.min(Decimal::from(cap)))
                }
            },
        }
    }

    /// What `lots` lots of `gross` each cost with the commission of the one order (none
    /// for no lot).
    fn order_total(&self, gross: Decimal, lots: u64) -> Result<Decimal, EngineError> {
        if lots == 0 {
            return Ok(Decimal::ZERO);
        }
        let total = checked(Decimal::from(lots).checked_mul(gross))?;
        checked(total.checked_add(self.fee(total)?))
    }

    /// The most lots of `gross` each that `budget` buys as one order with a commission by
    /// the order's gross: the largest `n` with `order_total(gross, n) <= budget` (the
    /// total never falls as `n` grows).
    fn lots_within(&self, budget: Decimal, gross: Decimal) -> Result<u64, EngineError> {
        let (mut low, mut high) = (0, floor_div(budget, gross)?);
        while low < high {
            let mid = low + (high - low).div_ceil(2);
            if self.order_total(gross, mid)? <= budget {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        Ok(low)
    }

    /// [`spread`] for a commission by each order's gross: the cash split evenly, then one
    /// more lot each in order while the cash left buys one.
    fn spread_fees(
        &self,
        cash: Decimal,
        grosses: &[Decimal],
        caps: &[u64],
        lots: &mut Vec<u64>,
    ) -> Result<(), EngineError> {
        if grosses.is_empty() {
            return Ok(());
        }
        let share = checked(cash.checked_div(Decimal::from(grosses.len() as u64)))?;
        let mut left = cash;
        for (&gross, &cap) in grosses.iter().zip(caps) {
            let n = self.lots_within(share, gross)?.min(cap);
            left = checked(left.checked_sub(self.order_total(gross, n)?))?;
            lots.push(n);
        }
        // One more lot each in fill order, round after round; a BUY whose next lot costs
        // more than the cash left is never bought again (the cash only falls).
        let mut active: Vec<usize> = (0..grosses.len()).filter(|&j| lots[j] < caps[j]).collect();
        while !active.is_empty() {
            for &j in &active {
                let more = checked(
                    self.order_total(grosses[j], lots[j] + 1)?
                        .checked_sub(self.order_total(grosses[j], lots[j])?),
                )?;
                if more <= left {
                    lots[j] += 1;
                    left -= more;
                }
            }
            let mut next = Vec::with_capacity(active.len());
            for &j in &active {
                let more = checked(
                    self.order_total(grosses[j], lots[j] + 1)?
                        .checked_sub(self.order_total(grosses[j], lots[j])?),
                )?;
                if lots[j] < caps[j] && more <= left {
                    next.push(j);
                }
            }
            active = next;
        }
        Ok(())
    }

    /// The engine with the broker's commission `fees` (costs.md §3). A commission by the
    /// order's gross needs a zero [`Costs::commission_rate`] and [`Sizing::AtDecision`].
    pub fn with_fees(mut self, fees: Fees) -> Result<Engine, EngineError> {
        if !matches!(fees, Fees::Rate) {
            if !self.commission.is_zero() {
                return Err(EngineError::CostModelUnsupported);
            }
            self.afford_factor = f64::INFINITY;
        }
        self.fees = fees;
        Ok(self)
    }

    /// Pre-selection at D: whether the current cash buys the pre-selected lots (one, or
    /// [`Engine::with_preselect_lots`]) at `price` (the latest price known at D) with
    /// costs. Never uses the unknown next open.
    pub fn affordable(&self, instrument: Instrument, price: f64) -> Result<bool, EngineError> {
        match self.affordable_by_float(instrument, price) {
            Some(affordable) => Ok(affordable),
            None => {
                let cost = checked(
                    self.unit_cost(instrument, decimal(price)?)?
                        .checked_mul(Decimal::from(self.preselect_lots)),
                )?;
                if self.proceeds == Proceeds::SameMorning {
                    // The bound is a float: the borderline is left to the sizing.
                    return Ok(float(cost) <= self.preselect_cash() * (1.0 + 1e-9));
                }
                Ok(self.budget()? >= cost)
            }
        }
    }

    /// [`Engine::affordable`] when the float comparison decides it: unless the two sides
    /// are within float error of each other (`None` then).
    #[inline]
    pub fn affordable_by_float(&self, instrument: Instrument, price: f64) -> Option<bool> {
        if !(price.is_finite() && price > 0.0) {
            return Some(false);
        }
        // The price of as many shares as the run's unit has for one of the instrument's.
        let price = price * self.unit_scale(instrument);
        if self.clearly_affordable(price) {
            return Some(true);
        }
        if price * self.lot_factor * self.preselect_lots as f64
            > self.preselect_cash() * (1.0 + 1e-9)
        {
            return Some(false);
        }
        None
    }

    /// Whether [`Engine::affordable`] says yes by the float comparison alone. Then every
    /// positive finite price up to `price` is affordable too, so a caller holding the
    /// highest of many prices can skip the others.
    #[inline]
    pub fn clearly_affordable(&self, price: f64) -> bool {
        price.is_finite()
            && price > 0.0
            && price * self.afford_factor * (self.preselect_lots as f64)
                < self.preselect_cash() * (1.0 - 1e-9)
    }

    /// Whether one lot at the open `price` is beyond the cash by more than float error, so
    /// that the decimal sizing would give no lot. Only for prices whose decimal sizing
    /// cannot fail, so skipping it never hides an error.
    fn clearly_unaffordable(&self, instrument: Instrument, price: f64) -> bool {
        self.margin.is_none()
            && (1e-6..=1e12).contains(&price)
            && price * self.unit_scale(instrument) * self.lot_factor
                > self.cash_float * (1.0 + 1e-9)
    }

    /// The opening of `session`: converts held shares by the session's factor (a fraction
    /// of a share is paid in cash, and a position left without a whole share is closed out
    /// with its pending orders cancelled), expires unheld BUY signals without an open, then
    /// fills every due SELL before the BUYs in
    /// purchase order, each BUY sized from the cash actually left.
    pub fn open(&mut self, session: Date, quotes: &impl Quotes) -> Result<Opening, EngineError> {
        let mut out = Opening::default();
        if let Some(book) = self.margin.as_deref_mut() {
            book.session = session;
        }
        // The year the day's fills settle in, for the tax.
        let year = if self.tax.is_some() {
            quotes.settlement_year(session)
        } else {
            0
        };
        // Positions a conversion left without a whole share, in instrument order.
        let mut closed: Vec<Instrument> = Vec::new();
        for (&instrument, position) in &mut self.positions {
            position.bars += 1;
            if let Some(lots) = &mut position.later.0 {
                for lot in lots.iter_mut() {
                    lot.bars += 1;
                }
            }
            let bar = quotes.bar(instrument);
            let factor = match quotes.factor(instrument) {
                // No price row and no factor row: carried unchanged (unquoted holding), unless
                // the instrument is delisted: then it is cashed in at its latest close.
                FactorRow::Absent if bar.is_none() => {
                    if let Some(reason) = quotes.delisting_settlement(instrument) {
                        let price = position.mark();
                        let gross = checked(Decimal::from(position.quantity).checked_mul(price))?;
                        let interest = match self.margin.as_deref_mut() {
                            Some(book) => book.repay(instrument, 1, 1, session)?,
                            None => Decimal::ZERO,
                        };
                        let withheld = match &mut self.tax {
                            Some(tax) => tax.sold(
                                instrument,
                                year,
                                position.quantity,
                                true,
                                gross - interest,
                            )?,
                            None => Decimal::ZERO,
                        };
                        self.cash = checked(self.cash.checked_add(gross - withheld - interest))?;
                        self.cash_float = float(self.cash);
                        out.settlements.push(Settlement {
                            instrument,
                            session,
                            quantity: position.quantity,
                            price: float(price),
                            cash_in: float(gross),
                            tax: float(withheld),
                            interest: float(interest),
                            reason,
                        });
                        // The position is closed out below, and its pending orders cancelled.
                        closed.push(instrument);
                    }
                    continue;
                }
                FactorRow::Absent => {
                    return Err(EngineError::ShareFactorUnavailable {
                        instrument,
                        session,
                    });
                }
                // A NULL factor is 1 (no conversion).
                FactorRow::Null => continue,
                FactorRow::Value(factor) => factor,
            };
            let Some(conversion) = ShareConversion::of(factor)? else {
                continue;
            };
            let ShareConversion { p, q } = conversion;
            // Each lot is converted by itself (a fraction of a share is cut off lot by lot).
            let convert = |quantity: u64| conversion.shares(quantity);
            let (mut after, mut rest) = convert(position.first_quantity());
            for lot in position.later.iter() {
                let (a, r) = convert(lot.quantity);
                after += a;
                rest += r;
            }
            if after > u128::from(MAX_QUANTITY) {
                return Err(EngineError::QuantityNotExactlyRepresentable);
            }
            let after = after as u64;
            // The fraction (rest/q new shares) is paid in cash at the latest known price
            // restated per new share (mark·q/p): rest/q × mark·q/p = rest × mark / p. The
            // session's close is not known at its open; no cost is charged.
            let cash_in_lieu = if rest == 0 {
                Decimal::ZERO
            } else {
                checked(
                    Decimal::from(rest)
                        .checked_mul(position.mark())
                        .and_then(|v| v.checked_div(Decimal::from(p))),
                )?
            };
            // The fraction is a sale (costs.md §4.1): its tax is withheld from the cash paid.
            let withheld = match &mut self.tax {
                Some(tax) => tax.converted(
                    instrument,
                    year,
                    (u128::from(p), u128::from(q)),
                    (position.quantity, after, rest),
                    cash_in_lieu,
                )?,
                None => Decimal::ZERO,
            };
            out.adjustments.push(ShareAdjustment {
                instrument,
                session,
                factor,
                quantity_before: position.quantity,
                quantity_after: after,
                fraction: rest as f64 / q as f64,
                cash_in_lieu: float(cash_in_lieu),
                tax: float(withheld),
            });
            if rest != 0 {
                self.cash = checked(self.cash.checked_add(cash_in_lieu - withheld))?;
                self.cash_float = float(self.cash);
            }
            if after == 0 {
                // Nothing whole is left: the position is closed out (below).
                closed.push(instrument);
                continue;
            }
            if !position.later.is_empty() {
                // The lots are left as converted; a lot left without a whole share is gone, and
                // when the first is, the first of the lots bought later takes its place.
                let first = convert(position.first_quantity()).0;
                for lot in position.later.iter_mut() {
                    lot.quantity = convert(lot.quantity).0 as u64;
                }
                position.later.retain(|lot| lot.quantity > 0);
                if first == 0 {
                    position.promote();
                }
            }
            position.entered = convert(position.entered).0 as u64;
            position.quantity = after;
            let restate = |price: Decimal| checked(conversion.price(price));
            if let Some(close) = position.close {
                position.close = Some(restate(close)?);
            }
            position.entry_price = restate(position.entry_price)?;
            position.first_price = restate(position.first_price)?;
            let ratio = conversion.per_share();
            position.high *= ratio;
            position.low *= ratio;
            position.close_high *= ratio;
            for (cell, per_share) in position.snapshot.iter_mut().zip(&self.per_share) {
                if *per_share {
                    cell.value *= ratio;
                }
            }
            for lot in position.later.iter_mut() {
                lot.price = restate(lot.price)?;
                lot.high *= ratio;
                lot.low *= ratio;
                lot.close_high *= ratio;
                for (cell, per_share) in lot.snapshot.iter_mut().zip(&self.per_share) {
                    if *per_share {
                        cell.value *= ratio;
                    }
                }
            }
        }
        for i in &closed {
            self.positions.remove(i);
            // A conversion left nothing whole of a margin position: its loan is repaid
            // with its interest.
            if let Some(book) = self.margin.as_deref_mut()
                && book.owed.contains_key(i)
            {
                let interest = book.repay(*i, 1, 1, session)?;
                self.cash = checked(self.cash.checked_sub(interest))?;
                self.cash_float = float(self.cash);
            }
        }
        // One pass over the pending orders: an order of a position closed out above is
        // cancelled at the open, an unheld BUY without a row expires, and every due order
        // (decided before the session, with a row) leaves the pending ones here: it fills or
        // is released. The rest stay pending, in instrument order.
        let (mut sells, mut buys) = (
            std::mem::take(&mut self.sells),
            std::mem::take(&mut self.buys),
        );
        let mut slots = std::mem::take(&mut self.slots);
        sells.clear();
        buys.clear();
        let mut kept = std::mem::take(&mut self.spare);
        kept.clear();
        let mut pending = std::mem::take(&mut self.pending);
        let halted = quotes.market_halted();
        // The pending orders' opens, looked up in one batch.
        self.instruments.clear();
        self.instruments.extend(pending.iter().map(|(i, _)| *i));
        quotes.opens(&self.instruments, &mut self.opens);
        for (&(i, order), &open) in pending.iter().zip(&self.opens) {
            if closed.binary_search(&i).is_ok() {
                self.snapshots.remove(&order.order_id);
                if !self.lot_terms.is_empty() {
                    self.lot_terms.remove(&order.order_id);
                }
                cancelled_facts(&order, i, Moment::open(session), &mut out.orders);
                continue;
            }
            let buy = order.direction == Direction::Buy;
            if buy && open.is_none() && !self.positions.contains_key(&i) {
                out.expired_buys += 1;
                self.snapshots.remove(&order.order_id);
                continue;
            }
            // An order accepted before an all-day halt is not carried into the later days
            // (an unheld BUY has expired above): the held instrument's SELL or ADD BUY is
            // cancelled, and the next decision is made at the close of the next session.
            if halted && order.decision < session {
                self.snapshots.remove(&order.order_id);
                if !self.lot_terms.is_empty() {
                    self.lot_terms.remove(&order.order_id);
                }
                cancelled_facts(&order, i, Moment::open(session), &mut out.orders);
                continue;
            }
            match open {
                Some(open) if order.decision < session => {
                    if self.stuck_at_limit(quotes, i, &order, open) {
                        if buy && !self.positions.contains_key(&i) {
                            // An unheld BUY is a market order of the day: it is not carried.
                            self.snapshots.remove(&order.order_id);
                            out.orders.push(OrderFact {
                                order_id: order.order_id,
                                instrument: i,
                                decision: order.decision,
                                resolution: Moment::open(session),
                                direction: order.direction,
                                priority: order.priority,
                                submission: order.submission,
                                exit_term: order.exit_term,
                                lot: 0,
                                status: Status::Unfilled,
                                fill: None,
                                cash_before: None,
                                cash_after: None,
                            });
                        } else {
                            out.limit_day_waits += 1;
                            // The carried order keeps its base as restated by this session's
                            // split, so the next session does not start from the old one.
                            let mut order = order;
                            if buy && let Some(base) = self.restated_base(quotes, i, &order) {
                                order.base = Some(float(base));
                            }
                            kept.push((i, order));
                        }
                        continue;
                    }
                    let due = Due {
                        instrument: i,
                        open,
                        volume: if buy { quotes.volume(i) } else { None },
                        order,
                    };
                    if buy {
                        buys.push(due);
                    } else {
                        sells.push(due);
                    }
                }
                _ => {
                    // A pending BUY stays with no open (a session without a price row): a
                    // conversion on that session restates its base as the held position
                    // is restated.
                    let mut order = order;
                    if buy
                        && order.decision < session
                        && let Some(base) = self.restated_base(quotes, i, &order)
                    {
                        order.base = Some(float(base));
                    }
                    kept.push((i, order));
                }
            }
        }
        pending.clear();
        self.pending = kept;
        self.spare = pending;
        // A new position's snapshots were taken at its decision, per share of that day: a
        // conversion at the session of its fill restates them as it restates the held
        // positions' (above).
        for due in &buys {
            let Some(cells) = self.snapshots.get_mut(&due.order.order_id) else {
                continue;
            };
            let FactorRow::Value(factor) = quotes.factor(due.instrument) else {
                continue;
            };
            let Some(conversion) = ShareConversion::of(factor)? else {
                continue;
            };
            let ratio = conversion.per_share();
            for (cell, per_share) in cells.iter_mut().zip(&self.per_share) {
                if *per_share {
                    cell.value *= ratio;
                }
            }
        }
        // The SELLs come in instrument order; they are sorted when their decisions differ.
        if !sells.is_sorted_by_key(due_key) {
            sells.sort_unstable_by_key(due_key);
        }
        buys_in_order(&buys, &mut slots);
        let mut lots = std::mem::take(&mut self.lots);
        let result = (|| {
            for due in &sells {
                self.execute(session, year, *due, None, &mut out)?;
            }
            lots.clear();
            if self.allocation.max_positions.is_some() && self.sizing == Sizing::AtOpen {
                self.allocate(slots.iter().map(|&k| &buys[k as usize]), &mut lots)?;
            }
            for (n, &k) in slots.iter().enumerate() {
                let due = buys[k as usize];
                let planned = due.order.lots.or_else(|| lots.get(n).copied());
                self.execute(session, year, due, planned, &mut out)?;
            }
            Ok(())
        })();
        (self.sells, self.buys, self.slots, self.lots) = (sells, buys, slots, lots);
        result.map(|()| out)
    }

    /// Whether the order cannot fill at this open because the stock is stuck at a price limit
    /// (quantity-engine.md §4.2a): the session is a single price (open = high = low = close)
    /// that is at or beyond the upper limit of the base price for a BUY, at or below the
    /// lower limit for a SELL. The base price is D's close (unadjusted, restated by the
    /// session's factor) for a BUY and the holding's latest close (already restated) for a
    /// SELL. Without a base, or a price that is not a number, the order is not stuck.
    fn stuck_at_limit(
        &self,
        quotes: &impl Quotes,
        instrument: Instrument,
        order: &Pending,
        open: f64,
    ) -> bool {
        let Some(bar) = quotes.bar(instrument) else {
            return false;
        };
        if !(bar.open == bar.high && bar.high == bar.low && bar.low == bar.close) {
            return false;
        }
        let Ok(open) = decimal(open) else {
            return false;
        };
        let buy = order.direction == Direction::Buy;
        let base = if buy {
            let Some(base) = self.restated_base(quotes, instrument, order) else {
                return false;
            };
            base
        } else {
            let Some(base) = self.positions.get(&instrument).and_then(|p| p.close) else {
                return false;
            };
            base
        };
        at_price_limit(buy, base, open)
    }

    /// A BUY's base price for the price limits at this session: D's close (unadjusted),
    /// restated by the session's factor ratio (quantity-engine.md §4.2a). `None` without a
    /// base or when it is not a price.
    fn restated_base(
        &self,
        quotes: &impl Quotes,
        instrument: Instrument,
        order: &Pending,
    ) -> Option<Decimal> {
        let Some(Ok(base)) = order.base.map(decimal) else {
            return None;
        };
        match quotes.factor(instrument) {
            FactorRow::Value(factor) => match ShareConversion::of(factor) {
                Ok(Some(conversion)) => conversion.price(base),
                Ok(None) => Some(base),
                Err(_) => None,
            },
            _ => Some(base),
        }
    }

    /// The lots of each due BUY (in fill order) under the allocation, from the cash after
    /// the SELLs: the cash split evenly, then one more lot each in fill order while the cash
    /// left buys one.
    fn allocate<'d>(
        &self,
        buys: impl Iterator<Item = &'d Due> + Clone,
        lots: &mut Vec<u64>,
    ) -> Result<(), EngineError> {
        let costs: Vec<Decimal> = buys
            .clone()
            .map(|due| self.unit_cost(due.instrument, decimal(due.open)?))
            .collect::<Result<_, _>>()?;
        if costs.is_empty() {
            return Ok(());
        }
        let caps = vec![u64::MAX; costs.len()];
        spread(self.budget()?, &costs, &caps, lots)
    }

    /// Fills a due order at the open of `session`, or releases a BUY whose lot the cash
    /// does not buy. `planned` is a BUY's lots under the allocation (at most what the cash
    /// left buys); without it a BUY buys the most lots the cash left buys.
    fn execute(
        &mut self,
        session: Date,
        year: i32,
        due: Due,
        planned: Option<u64>,
        out: &mut Opening,
    ) -> Result<(), EngineError> {
        let Due {
            instrument,
            open,
            volume,
            order,
        } = due;
        let buy = order.direction == Direction::Buy;
        let unit = self.unit_of(instrument);
        // A BUY whose lot is clearly beyond the cash left is released without an
        // order, as the decimal sizing below would release it.
        if buy && self.clearly_unaffordable(instrument, open) {
            out.released_buys += 1;
            self.snapshots.remove(&order.order_id);
            return Ok(());
        }
        if order.sold_lots() != 0 {
            return self.sell_lots(session, year, due, out);
        }
        if buy && self.margin.is_some() && self.allocation.add_buy == Some(AddBuy::Lots) {
            return Err(EngineError::HoldingRuleUnsupported);
        }
        let open = decimal(open)?;
        let before = self.cash;
        // What a BUY is paid from: the cash, or a margin account's room.
        let funds = if buy { self.budget()? } else { before };
        let one = Decimal::ONE;
        let (quantity, price, fee, tax, after, lot, interest) = match order.direction {
            Direction::Sell => {
                let allocation = self.allocation;
                let position = self
                    .positions
                    .get_mut(&instrument)
                    .expect("a SELL is pending only for a holding");
                let sold = match order.submission.stage() {
                    // The share of the first BUY's lots that the stage sells at this open
                    // (after a conversion), rounded down.
                    Some(_) => {
                        stage_lots(
                            position.entered / unit,
                            position.quantity / unit,
                            allocation.stage_ratio(position.stage),
                        ) * unit
                    }
                    None => position.quantity,
                };
                if sold == 0 {
                    // A conversion at this open left fewer than two lots: the first stage
                    // sells nothing, and its order is cancelled at the open.
                    cancelled_facts(&order, instrument, Moment::open(session), &mut out.orders);
                    return Ok(());
                }
                let held = position.quantity;
                let all = sold == held;
                if all {
                    self.positions.remove(&instrument);
                } else {
                    position.quantity -= sold;
                    position.stage += 1;
                }
                let price = checked(open.checked_mul(one - self.slip))?;
                let gross = checked(Decimal::from(sold).checked_mul(price))?;
                let fee = self.fee(gross)?;
                let interest = match self.margin.as_deref_mut() {
                    Some(book) => book.repay(instrument, sold, held, session)?,
                    None => Decimal::ZERO,
                };
                let tax = match &mut self.tax {
                    Some(tax) => tax.sold(instrument, year, sold, all, gross - fee - interest)?,
                    None => Decimal::ZERO,
                };
                let after = checked(before.checked_add(gross - fee - tax - interest))?;
                (-(sold as i64), price, fee, tax, after, 0, interest)
            }
            Direction::Buy => {
                let price = checked(open.checked_mul(one + self.slip))?;
                let most = if matches!(self.fees, Fees::Rate) {
                    floor_div(funds, self.unit_cost(instrument, open)?)?
                } else {
                    self.lots_within(funds, Decimal::from(unit) * price)?
                };
                let affordable = planned.map_or(most, |planned| planned.min(most));
                // The session's volume bounds what the open can fill (quantity-engine.md
                // §4.2a); a session without a volume bounds nothing.
                let lots = match volume {
                    Some(volume) if volume.is_finite() => {
                        affordable.min(((volume * VOLUME_SHARE) / unit as f64).floor() as u64)
                    }
                    _ => affordable,
                };
                let quantity = lots
                    .checked_mul(unit)
                    .ok_or(EngineError::QuantityNotExactlyRepresentable)?;
                if let Some(volume) =
                    volume.filter(|v| self.volume_records && v.is_finite() && affordable > 0)
                {
                    out.volume_limits.push(VolumeLimit {
                        order_id: order.order_id,
                        instrument,
                        session,
                        lots_before: affordable,
                        unit,
                        volume,
                        lots_filled: lots,
                        price: (lots > 0).then(|| float(price)),
                    });
                }
                if quantity == 0 {
                    if affordable == 0 {
                        // Cannot buy one lot: the signal is released without an order.
                        out.released_buys += 1;
                    } else {
                        out.volume_released += 1;
                        self.snapshots.remove(&order.order_id);
                    }
                    return Ok(());
                }
                if lots < affordable {
                    out.volume_capped += 1;
                }
                let gross = checked(Decimal::from(quantity).checked_mul(price))?;
                let fee = self.fee(gross)?;
                let after = checked(before.checked_sub(gross + fee))?;
                if let Some(book) = self.margin.as_deref_mut() {
                    book.owed.entry(instrument).or_default().push(Tranche {
                        entry: session,
                        gross,
                    });
                }
                let mut snapshot = self.snapshots.remove(&order.order_id);
                let mut lot = 0;
                if self.allocation.add_buy == Some(AddBuy::Lots) {
                    lot = self.add_lot(instrument, quantity, price, &mut snapshot);
                }
                let position = self
                    .positions
                    .entry(instrument)
                    .or_insert_with(|| Position {
                        quantity: 0,
                        entered: quantity,
                        close: None,
                        entry_price: price,
                        first_price: price,
                        high: f64::NAN,
                        low: f64::NAN,
                        close_high: f64::NAN,
                        bars: 0,
                        stage: 0,
                        snapshot: snapshot.unwrap_or_default(),
                        lot: 0,
                        next_lot: 1,
                        later: Later::default(),
                    });
                if let Some(tax) = &mut self.tax {
                    tax.bought(instrument, position.quantity, quantity, gross + fee)?;
                }
                if position.quantity > 0 && lot == 0 {
                    // The average fill price over the shares held and bought.
                    let held = Decimal::from(position.quantity);
                    let total = Decimal::from(position.quantity + quantity);
                    position.entry_price = checked(
                        position
                            .entry_price
                            .checked_mul(held)
                            .and_then(|v| v.checked_add(gross))
                            .and_then(|v| v.checked_div(total)),
                    )?;
                }
                position.quantity += quantity;
                if position.quantity > MAX_QUANTITY {
                    return Err(EngineError::QuantityNotExactlyRepresentable);
                }
                (
                    quantity as i64,
                    price,
                    fee,
                    Decimal::ZERO,
                    after,
                    lot,
                    Decimal::ZERO,
                )
            }
        };
        if after < Decimal::ZERO && self.margin.is_none() {
            return Err(EngineError::CashNegative);
        }
        self.cash = after;
        self.cash_float = float(after);
        let fill = Fill {
            instrument,
            session,
            quantity,
            price: float(price),
            cost: if self.tax.is_some() {
                float(fee + tax)
            } else {
                float(fee)
            },
            tax: if self.tax.is_some() { float(tax) } else { 0.0 },
            interest: float(interest),
        };
        out.orders.push(OrderFact {
            order_id: order.order_id,
            instrument,
            decision: order.decision,
            resolution: Moment::open(session),
            direction: order.direction,
            priority: order.priority,
            submission: order.submission,
            exit_term: order.exit_term,
            lot,
            status: Status::Filled,
            fill: Some(fill),
            cash_before: Some(float(before)),
            cash_after: Some(float(after)),
        });
        Ok(())
    }

    /// Fills a due SELL of lots ([`AddBuy::Lots`]) at the open of `session`: one fill, and one
    /// order id, per lot sold, in the lots' order. A lot that is no longer held, or whose first
    /// stage sells nothing (a conversion at this open left it fewer than two lots), is
    /// cancelled.
    fn sell_lots(
        &mut self,
        session: Date,
        year: i32,
        due: Due,
        out: &mut Opening,
    ) -> Result<(), EngineError> {
        let Due {
            instrument,
            open,
            order,
            ..
        } = due;
        let open = decimal(open)?;
        let terms = self.lot_terms.remove(&order.order_id);
        let stage1 = order.submission.stage().is_some();
        // The first stage sells the holding's shares (of the lots of its first BUY, as
        // without lots), from its oldest lots first: each lot gives what it holds, until
        // `owed` is paid.
        let mut owed = match self.positions.get(&instrument) {
            Some(position) if stage1 => self.first_stage(instrument, position),
            _ => 0,
        };
        let mut staged = false;
        let mut n = 0;
        for number in 0..MAX_LOTS {
            if order.sold_lots() >> number & 1 == 0 {
                continue;
            }
            let order_id = order.order_id + n;
            n += 1;
            let cancelled = |out: &mut Opening| {
                let one = Pending {
                    order_id,
                    lots: Some(1 << number),
                    ..order
                };
                cancelled_facts(&one, instrument, Moment::open(session), &mut out.orders);
            };
            let Some(position) = self.positions.get_mut(&instrument) else {
                cancelled(out);
                continue;
            };
            // The lot: `None` is the position's own fields, else the index into `later`.
            let at = if position.lot == number {
                None
            } else if let Some(at) = position.later.iter().position(|l| l.number == number) {
                Some(at)
            } else {
                cancelled(out);
                continue;
            };
            let held = match at {
                None => position.first_quantity(),
                Some(at) => position.later[at].quantity,
            };
            let sold = if stage1 { held.min(owed) } else { held };
            if sold == 0 {
                cancelled(out);
                continue;
            }
            owed = owed.saturating_sub(sold);
            let all = sold == position.quantity;
            if all {
                self.positions.remove(&instrument);
            } else {
                position.quantity -= sold;
                if stage1 && !staged {
                    position.stage += 1;
                    staged = true;
                }
                if sold == held {
                    // The whole lot went.
                    match at {
                        None => position.promote(),
                        Some(at) => {
                            position.later.remove(at);
                        }
                    }
                } else if let Some(at) = at {
                    // Part of a later lot (part of the first lot is `quantity` itself).
                    position.later[at].quantity -= sold;
                }
            }
            let before = self.cash;
            let price = checked(open.checked_mul(Decimal::ONE - self.slip))?;
            let gross = checked(Decimal::from(sold).checked_mul(price))?;
            let fee = self.fee(gross)?;
            let tax = match &mut self.tax {
                Some(tax) => tax.sold(instrument, year, sold, all, gross - fee)?,
                None => Decimal::ZERO,
            };
            let after = checked(before.checked_add(gross - fee - tax))?;
            if after < Decimal::ZERO {
                return Err(EngineError::CashNegative);
            }
            self.cash = after;
            self.cash_float = float(after);
            out.orders.push(OrderFact {
                order_id,
                instrument,
                decision: order.decision,
                resolution: Moment::open(session),
                direction: order.direction,
                priority: order.priority,
                submission: order.submission,
                exit_term: terms
                    .as_ref()
                    .and_then(|t| t.iter().find(|(lot, _)| *lot == number))
                    .map_or(order.exit_term, |&(_, term)| term),
                lot: number,
                status: Status::Filled,
                fill: Some(Fill {
                    instrument,
                    session,
                    quantity: -(sold as i64),
                    price: float(price),
                    cost: if self.tax.is_some() {
                        float(fee + tax)
                    } else {
                        float(fee)
                    },
                    tax: if self.tax.is_some() { float(tax) } else { 0.0 },
                    interest: 0.0,
                }),
                cash_before: Some(float(before)),
                cash_after: Some(float(after)),
            });
        }
        Ok(())
    }

    /// The session's closes become known for the held instruments that have a row.
    pub fn close(&mut self, quotes: &impl Quotes) -> Result<(), EngineError> {
        for (&instrument, position) in &mut self.positions {
            if let Some(bar) = quotes.bar(instrument) {
                position.close = Some(decimal(bar.close)?);
                position.high = position.high.max(bar.high);
                position.low = position.low.min(bar.low);
                position.close_high = position.close_high.max(bar.close);
                for lot in position.later.iter_mut() {
                    lot.high = lot.high.max(bar.high);
                    lot.low = lot.low.min(bar.low);
                    lot.close_high = lot.close_high.max(bar.close);
                }
            }
        }
        if self.proceeds == Proceeds::SameMorning {
            self.sell_bound = self
                .positions
                .values()
                .map(|position| position.quantity as f64 * float(position.mark()))
                .sum();
        }
        if self.margin.is_some() {
            self.margin_close()?;
        }
        Ok(())
    }

    /// The decision at D of `session`. `candidates` are in instrument order;
    /// `observed(i)` tells whether instrument `i` has a price row on the session (a held
    /// or pending instrument without one is carried unchanged). Stops when a held or
    /// pending observed instrument has no candidate; otherwise a pending order is replaced
    /// by the latest decision (or cancelled), an Exit sells the whole holding, and a
    /// permitted Entry becomes a ranked BUY signal. An unknown Exit is no Exit on the day:
    /// the holding is kept, and a pending order of the instrument is kept unchanged (no new
    /// order replaces it).
    pub fn decide(
        &mut self,
        session: Date,
        candidates: &[Candidate],
        observed: impl Fn(Instrument) -> bool,
    ) -> Result<Vec<OrderFact>, EngineError> {
        self.decide_with_terms(session, candidates, observed, |_| 0)
    }

    /// [`Engine::decide`], with `exit_term(i)` carried on the `EXIT_ALL` of instrument `i`
    /// ([`OrderFact::exit_term`]): which operand of the Exit held, for the caller's own count
    /// (the engine does not read it, and asks only for the instruments it sells).
    pub fn decide_with_terms(
        &mut self,
        session: Date,
        candidates: &[Candidate],
        observed: impl Fn(Instrument) -> bool,
        exit_term: impl Fn(Instrument) -> u8,
    ) -> Result<Vec<OrderFact>, EngineError> {
        let decided = |i: Instrument| {
            candidates
                .binary_search_by_key(&i, |c| c.instrument)
                .is_ok()
        };
        let missing: Vec<Instrument> = self
            .carried()
            .into_iter()
            .filter(|&i| observed(i) && !decided(i))
            .collect();
        if !missing.is_empty() {
            return Err(EngineError::InputMissing {
                decision: session,
                instruments: missing,
            });
        }
        debug_assert!(candidates.is_sorted_by_key(|c| c.instrument));
        let halted = self.buys_halted(session);
        // The caller applied the holding limit first ([`Engine::limit_buys`]).
        debug_assert!(
            halted || !self.drops_buys(candidates),
            "limit_buys before decide"
        );
        let mut cancelled = Vec::new();
        // The pending orders and the holdings are walked along the candidates (all in
        // instrument order): the pending orders of the candidates are replaced, the others
        // kept, and the new signals put in between, so that the result stays in instrument
        // order. The spare list ([`Engine::open`]'s) is reused for it.
        let adds_lots = self.allocation.add_buy == Some(AddBuy::Lots);
        let lot_decisions = std::mem::take(&mut self.lot_decisions);
        let mut previous = std::mem::take(&mut self.pending);
        let mut merged = std::mem::take(&mut self.spare);
        merged.clear();
        merged.reserve(previous.len() + candidates.len());
        let mut holdings = std::mem::take(&mut self.instruments);
        holdings.clear();
        holdings.extend(self.positions.keys());
        // Cursors into the pending orders and the holdings.
        let (mut r, mut h) = (0, 0);
        for candidate in candidates {
            let i = candidate.instrument;
            // A margin account's own close of the holding (the call, the term).
            let forced = self.margin_exit(i, session);
            while r < previous.len() && previous[r].0 < i {
                merged.push(previous[r]);
                r += 1;
            }
            if r < previous.len() && previous[r].0 == i {
                if candidate.exit.is_none() && !candidate.delisting && forced.is_none() {
                    // An unknown Exit decides nothing for the pending order: it stays as it
                    // is, and the day's decision submits nothing for the instrument.
                    merged.push(previous[r]);
                    r += 1;
                    continue;
                }
                let previous = previous[r].1;
                r += 1;
                self.snapshots.remove(&previous.order_id);
                if !self.lot_terms.is_empty() {
                    self.lot_terms.remove(&previous.order_id);
                }
                cancelled_facts(&previous, i, Moment::decision(session), &mut cancelled);
            }
            while h < holdings.len() && holdings[h] < i {
                h += 1;
            }
            let held = holdings.get(h) == Some(&i);
            // With lots, what the caller judged: the Exit per lot, the first stage of the holding
            // (one stage for the holding, sold from its oldest lots).
            let (judged, judged_stage1): (&[LotDecision], bool) = if adds_lots && held {
                lot_decisions
                    .binary_search_by_key(&i, |(k, _, _)| *k)
                    .map_or((&[][..], false), |k| {
                        (&lot_decisions[k].1, lot_decisions[k].2)
                    })
            } else {
                (&[], false)
            };
            let stage1 =
                if adds_lots {
                    judged_stage1
                        && held
                        && self.positions.get(&i).is_some_and(|p| {
                            p.stage < self.stage_count() && self.first_stage(i, p) > 0
                        })
                } else {
                    candidate.exit1
                        && held
                        && self.positions.get(&i).is_some_and(|p| {
                            p.stage < self.stage_count() && self.first_stage(i, p) > 0
                        })
                };
            let (direction, priority, submission) = if candidate.exit == Some(true) && held {
                (Direction::Sell, None, Submission::ExitAll)
            } else if candidate.delisting {
                if !held {
                    continue;
                }
                (Direction::Sell, None, Submission::ExitDelisting)
            } else if let Some(submission) = forced {
                (Direction::Sell, None, submission)
            } else if stage1 {
                let stage = self.positions.get(&i).map_or(0, |p| p.stage);
                (Direction::Sell, None, Submission::of_stage(stage))
            } else if let Some(rank) = candidate.buy_rank.filter(|_| !halted) {
                let submission = if held {
                    Submission::EntryAdd
                } else {
                    Submission::EntryNew
                };
                (Direction::Buy, Some(rank), submission)
            } else {
                continue;
            };
            let (lots, base) = match (direction, self.sizing) {
                (Direction::Buy, Sizing::AtDecision(_)) => {
                    let Ok(at) = self.planned.binary_search_by_key(&i, |&(p, _, _)| p) else {
                        return Err(EngineError::BuyNotSized {
                            decision: session,
                            instrument: i,
                        });
                    };
                    let (_, lots, base) = self.planned[at];
                    (Some(lots), Some(base))
                }
                _ => (None, None),
            };
            // A SELL of lots has an order id per lot sold.
            let mut sold_lots = 0_u64;
            if adds_lots && direction == Direction::Sell {
                sold_lots = self.sold_lot_bits(i, judged, submission, candidate.delisting);
            }
            self.last_order_id += 1;
            let first_id = self.last_order_id;
            if sold_lots != 0 {
                self.last_order_id += u64::from(sold_lots.count_ones()) - 1;
            }
            merged.push((
                i,
                Pending {
                    order_id: first_id,
                    decision: session,
                    direction,
                    priority,
                    submission,
                    exit_term: if submission == Submission::ExitAll {
                        exit_term(i)
                    } else {
                        0
                    },
                    lots: if sold_lots != 0 {
                        Some(sold_lots)
                    } else {
                        lots
                    },
                    base,
                },
            ));
        }
        merged.extend_from_slice(&previous[r..]);
        previous.clear();
        self.spare = previous;
        self.pending = merged;
        self.instruments = holdings;
        Ok(cancelled)
    }

    /// Cash plus every holding at its latest known close.
    pub fn valuate(&self) -> Result<Valuation, EngineError> {
        let mut equity = self.cash;
        let mut positions = Vec::with_capacity(self.positions.len());
        for (&instrument, position) in &self.positions {
            let close = position
                .close
                .ok_or(EngineError::ValuationPriceUnavailable { instrument })?;
            let value = checked(Decimal::from(position.quantity).checked_mul(close))?;
            equity = checked(equity.checked_add(value))?;
            positions.push(PositionValue {
                instrument,
                quantity: position.quantity,
                price: float(close),
                market_value: float(value),
            });
        }
        Ok(Valuation {
            cash: float(self.cash),
            equity: float(equity),
            positions,
        })
    }
}

impl Engine {
    /// A BUY of `quantity` shares at `price` into a holding of a run that adds lots: a lot of
    /// its own (its fill price, no average), whose number is returned. 0 when the instrument is
    /// not held: the BUY opens it. Out of line, like the other code of lots.
    #[inline(never)]
    fn add_lot(
        &mut self,
        instrument: Instrument,
        quantity: u64,
        price: Decimal,
        snapshot: &mut Option<Box<[SnapshotCell]>>,
    ) -> u16 {
        let Some(position) = self.positions.get_mut(&instrument) else {
            return 0;
        };
        let lot = position.next_lot;
        position.next_lot += 1;
        position.later.push(Lot {
            number: lot,
            quantity,
            price,
            high: f64::NAN,
            low: f64::NAN,
            close_high: f64::NAN,
            bars: 0,
            snapshot: snapshot.take().unwrap_or_default(),
        });
        lot
    }
}

impl Engine {
    /// The lots the first stage of the holding of `i` takes its shares from, as bits: its oldest
    /// lots, in buying order, until [`Engine::first_stage`] shares are covered (the last of
    /// them may give only part of what it holds).
    fn stage_lot_bits(&self, i: Instrument) -> u64 {
        let position = &self.positions[&i];
        let mut need = self.first_stage(i, position);
        let first = position.first_quantity();
        let held = std::iter::once((position.lot, first))
            .chain(position.later.iter().map(|l| (l.number, l.quantity)));
        let mut bits = 0_u64;
        for (number, quantity) in held {
            if need == 0 {
                break;
            }
            bits |= 1 << number;
            need = need.saturating_sub(quantity);
        }
        bits
    }

    /// The lots a SELL of a run that adds lots sells, as bits, and for an `EXIT_ALL` the
    /// terms they were judged by (kept for the order id the SELL is about to take). Out of
    /// line, so that the decision of a run without lots runs the code it ran before.
    #[inline(never)]
    fn sold_lot_bits(
        &mut self,
        i: Instrument,
        judged: &[LotDecision],
        submission: Submission,
        delisting: bool,
    ) -> u64 {
        let position = &self.positions[&i];
        let every = || std::iter::once(position.lot).chain(position.later.iter().map(|l| l.number));
        let bits = |pick: &dyn Fn(&LotDecision) -> bool| {
            judged
                .iter()
                .filter(|d| pick(d))
                .fold(0_u64, |bits, d| bits | 1 << d.lot)
        };
        let mut sold_lots = match submission {
            stage if stage.stage().is_some() => self.stage_lot_bits(i),
            Submission::ExitAll if !delisting => bits(&|d| d.exit),
            _ => every().fold(0, |bits, lot| bits | 1 << lot),
        };
        // The caller judged no lot: the whole holding, lot by lot.
        if sold_lots == 0 {
            sold_lots = every().fold(0, |bits, lot| bits | 1 << lot);
        }
        if submission == Submission::ExitAll {
            let terms: Vec<(u16, u8)> = judged
                .iter()
                .filter(|d| sold_lots >> d.lot & 1 == 1)
                .map(|d| (d.lot, d.exit_term))
                .collect();
            self.lot_terms
                .insert(self.last_order_id + 1, terms.into_boxed_slice());
        }
        sold_lots
    }
}

/// The facts of `order` cancelled at `resolution`: one, or with `sold_lots` one per lot sold,
/// each lot with the order id it was given.
#[inline(always)]
fn cancelled_facts(
    order: &Pending,
    instrument: Instrument,
    resolution: Moment,
    out: &mut Vec<OrderFact>,
) {
    if order.sold_lots() != 0 {
        return cancelled_lot_facts(order, instrument, resolution, out);
    }
    out.push(cancelled_fact(
        order,
        instrument,
        resolution,
        order.order_id,
        0,
    ));
}

fn cancelled_fact(
    order: &Pending,
    instrument: Instrument,
    resolution: Moment,
    order_id: u64,
    lot: u16,
) -> OrderFact {
    OrderFact {
        order_id,
        instrument,
        decision: order.decision,
        resolution,
        direction: order.direction,
        priority: order.priority,
        submission: order.submission,
        exit_term: order.exit_term,
        lot,
        status: Status::Cancelled,
        fill: None,
        cash_before: None,
        cash_after: None,
    }
}

/// [`cancelled_facts`] of a SELL of lots, one fact per lot sold.
#[inline(never)]
fn cancelled_lot_facts(
    order: &Pending,
    instrument: Instrument,
    resolution: Moment,
    out: &mut Vec<OrderFact>,
) {
    let mut n = 0;
    for lot in 0..MAX_LOTS {
        if order.sold_lots() >> lot & 1 == 1 {
            out.push(cancelled_fact(
                order,
                instrument,
                resolution,
                order.order_id + n,
                lot,
            ));
            n += 1;
        }
    }
}

/// The lots of BUYs whose lots cost `costs` (each at most `caps`) from `cash`
/// (quantity-engine.md §4.8): the cash split evenly, then one more lot each in order while
/// the cash left buys one.
fn spread(
    cash: Decimal,
    costs: &[Decimal],
    caps: &[u64],
    lots: &mut Vec<u64>,
) -> Result<(), EngineError> {
    if costs.is_empty() {
        return Ok(());
    }
    let share = checked(cash.checked_div(Decimal::from(costs.len() as u64)))?;
    let mut left = cash;
    for (cost, cap) in costs.iter().zip(caps) {
        let n = floor_div(share, *cost)?.min(*cap);
        left = checked(left.checked_sub(checked(Decimal::from(n).checked_mul(*cost))?))?;
        lots.push(n);
    }
    // The rest: one more lot each in fill order, round after round, while one is bought.
    // The rounds in which every BUY under its cap buys are taken at once; a BUY a round
    // skips (its lot costs more than the cash left) is never bought again.
    let mut active: Vec<usize> = (0..costs.len()).filter(|&j| lots[j] < caps[j]).collect();
    while !active.is_empty() {
        let round = active
            .iter()
            .try_fold(Decimal::ZERO, |sum, &j| checked(sum.checked_add(costs[j])))?;
        let headroom = active.iter().map(|&j| caps[j] - lots[j]).min().unwrap_or(0);
        let rounds = floor_div(left, round)?.min(headroom);
        if rounds > 0 {
            for &j in &active {
                lots[j] += rounds;
            }
            left = checked(left.checked_sub(checked(Decimal::from(rounds).checked_mul(round))?))?;
        } else {
            for &j in &active {
                if costs[j] <= left {
                    lots[j] += 1;
                    left -= costs[j];
                }
            }
            // The cash left is less than a round's: the pass skips at least one BUY.
            active.retain(|&j| costs[j] <= left);
        }
        active.retain(|&j| lots[j] < caps[j]);
    }
    Ok(())
}

/// `floor(cash / unit_cost)` exactly (both positive).
/// The next day on which the exchange is nominally open: a weekday other than 31 December
/// to 3 January (the calendar's holidays are not known here).
pub fn next_nominal_session(day: Date) -> Date {
    let mut next = day.next();
    loop {
        // 1970-01-01 was a Thursday: (d + 3) mod 7 is 5 or 6 on weekends.
        let weekend = (next.0 + 3).rem_euclid(7) >= 5;
        let (_, month, d) = next.ymd();
        let closed = (month == 12 && d == 31) || (month == 1 && d <= 3);
        if !weekend && !closed {
            return next;
        }
        next = next.next();
    }
}

fn floor_div(cash: Decimal, unit_cost: Decimal) -> Result<u64, EngineError> {
    if unit_cost <= Decimal::ZERO {
        return Err(EngineError::Arithmetic);
    }
    let mut lots = checked(cash.checked_div(unit_cost))?.trunc();
    // The quotient is rounded to the decimal precision; correct it to the exact floor.
    while lots > Decimal::ZERO && checked(lots.checked_mul(unit_cost))? > cash {
        lots -= Decimal::ONE;
    }
    while checked((lots + Decimal::ONE).checked_mul(unit_cost))? <= cash {
        lots += Decimal::ONE;
    }
    u64::try_from(lots).map_err(|_| EngineError::QuantityNotExactlyRepresentable)
}

/// The daily price limit (JPX 制限値幅) of a session whose base price is `base`: the width of
/// the first band whose bound is above `base`.
fn band_width(base: Decimal) -> i64 {
    BANDS
        .iter()
        .find(|&&(below, _)| base < Decimal::from(below))
        .map_or(TOP_WIDTH, |&(_, width)| width)
}

/// [`band_width`] in floats, for the float comparisons of the sizing at D.
fn band_width_float(base: f64) -> i64 {
    BANDS
        .iter()
        .find(|&&(below, _)| base < below as f64)
        .map_or(TOP_WIDTH, |&(_, width)| width)
}

/// The upper price limit of a session whose base price is `base` (the previous close):
/// `base` plus the daily price limit of its band (JPX 制限値幅, the bands below the base).
pub fn upper_limit(base: Decimal) -> Result<Decimal, EngineError> {
    checked(base.checked_add(Decimal::from(band_width(base))))
}

/// The lower price limit of a session whose base price is `base`: `base` less the width of
/// its band, and at least 1 yen.
pub fn lower_limit(base: Decimal) -> Result<Decimal, EngineError> {
    let lower = checked(base.checked_sub(Decimal::from(band_width(base))))?;
    Ok(lower.max(Decimal::ONE))
}

/// The lower and the upper price limit of a session whose base price is `base`.
pub fn price_limits(base: Decimal) -> Result<(Decimal, Decimal), EngineError> {
    Ok((lower_limit(base)?, upper_limit(base)?))
}

/// Whether a session of a single price `open` is at the price limit that stops an order: at
/// or beyond the upper limit of `base` for a BUY, at or below its lower limit for a SELL
/// (quantity-engine.md §4.2a). A base that is not a price stops nothing.
fn at_price_limit(buy: bool, base: Decimal, open: Decimal) -> bool {
    if base <= Decimal::ZERO {
        return false;
    }
    let Ok((lower, upper)) = price_limits(base) else {
        return false;
    };
    if buy { open >= upper } else { open <= lower }
}

/// [`at_price_limit`] for unadjusted prices in floats, for a caller that follows a price
/// from its adjusted series. The base is rounded to a thousandth of a yen, which absorbs the
/// float error of restating a price by a share conversion.
pub fn stuck_at_price_limit(buy: bool, base: f64, open: f64) -> bool {
    if !(base.is_finite() && open.is_finite()) {
        return false;
    }
    let (Ok(base), Ok(open)) = (decimal((base * 1000.0).round() / 1000.0), decimal(open)) else {
        return false;
    };
    at_price_limit(buy, base, open)
}

/// [`upper_limit`] in floats, for the float comparisons of the sizing at D.
fn upper_limit_float(base: f64) -> f64 {
    base + band_width_float(base) as f64
}

/// The indices of `candidates` with a BUY, in purchase order (by rank), into `order`
/// (taken, and to be given back). The ranks are 1, 2, … as a caller gives them, so each
/// index is placed at its rank; other ranks are sorted.
fn purchase_order(candidates: &[Candidate], order: &mut Vec<usize>) -> Vec<usize> {
    let mut ranked = std::mem::take(order);
    ranked.clear();
    ranked.resize(candidates.len(), usize::MAX);
    // Distinct ranks of 1 to the highest, as many as the BUYs, are 1, 2, … to their count.
    let (mut buys, mut highest, mut dense) = (0, 0, true);
    for (k, c) in candidates.iter().enumerate() {
        if let Some(rank) = c.buy_rank {
            buys += 1;
            highest = highest.max(rank as usize);
            match ranked.get_mut((rank as usize).wrapping_sub(1)) {
                Some(slot) if *slot == usize::MAX => *slot = k,
                _ => {
                    dense = false;
                    break;
                }
            }
        }
    }
    ranked.truncate(buys);
    if !dense || highest != buys {
        let mut by_rank: Vec<(u32, usize)> = candidates
            .iter()
            .enumerate()
            .filter_map(|(k, c)| c.buy_rank.map(|rank| (rank, k)))
            .collect();
        by_rank.sort_unstable();
        ranked.clear();
        ranked.extend(by_rank.into_iter().map(|(_, k)| k));
    }
    ranked
}

/// The share of a session's volume that a BUY may fill (quantity-engine.md §4.2a): a constant
/// of the spec (user decision 2026-11-10), not a setting of a Strategy or a Trading.
pub const VOLUME_SHARE: f64 = 1.0;

/// The daily price limits: (the base price is below, the width), and the width above.
const TOP_WIDTH: i64 = 10_000_000;
const BANDS: [(i64, i64); 33] = [
    (100, 30),
    (200, 50),
    (500, 80),
    (700, 100),
    (1_000, 150),
    (1_500, 300),
    (2_000, 400),
    (3_000, 500),
    (5_000, 700),
    (7_000, 1_000),
    (10_000, 1_500),
    (15_000, 3_000),
    (20_000, 4_000),
    (30_000, 5_000),
    (50_000, 7_000),
    (70_000, 10_000),
    (100_000, 15_000),
    (150_000, 30_000),
    (200_000, 40_000),
    (300_000, 50_000),
    (500_000, 70_000),
    (700_000, 100_000),
    (1_000_000, 150_000),
    (1_500_000, 300_000),
    (2_000_000, 400_000),
    (3_000_000, 500_000),
    (5_000_000, 700_000),
    (7_000_000, 1_000_000),
    (10_000_000, 1_500_000),
    (15_000_000, 3_000_000),
    (20_000_000, 4_000_000),
    (30_000_000, 5_000_000),
    (50_000_000, 7_000_000),
];

/// Leaves in `costs` its `free` least, in ascending order. The count of BUYs chosen is the
/// largest k ≤ `free` with at least k costs within cash / k, which is to say whose k-th
/// least cost is within it: the costs beyond the `free` least are never looked at, so a
/// day's candidates (thousands) are not all sorted.
fn least_sorted(costs: &mut Vec<Decimal>, free: usize) {
    if free == 0 {
        costs.clear();
    } else if costs.len() > free {
        costs.select_nth_unstable(free - 1);
        costs.truncate(free);
    }
    costs.sort_unstable();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A position that never adds a lot carries the later lots as one null pointer, so that
    /// the default runs copy no more than before lots existed (measured: the sweep's
    /// instruction count with a `Vec` there was 0.3% over main's, with the pointer under it).
    #[test]
    fn the_later_lots_of_a_position_are_one_pointer() {
        assert_eq!(std::mem::size_of::<Later>(), 8);
    }

    /// The pending order is copied for every decision and every due order: the lots of a SELL
    /// share a field with a BUY's lots, so that it is no larger than it was before lots.
    #[test]
    fn a_pending_order_is_no_larger_than_before_lots() {
        assert_eq!(std::mem::size_of::<Pending>(), 56);
    }

    /// The sizing at D compares floats; the limits of the open are decimals. Both read the same
    /// table, at every bound and just on both sides of it.
    #[test]
    fn the_float_and_the_decimal_limits_agree_around_every_bound() {
        let mut bases: Vec<f64> = vec![1.0, 0.5, 99.9];
        for &(below, _) in &BANDS {
            let below = below as f64;
            bases.extend([below - 1.0, below - 0.5, below, below + 0.5, below + 1.0]);
        }
        for base in bases {
            let exact = upper_limit(decimal(base).unwrap()).unwrap();
            assert_eq!(float(exact), upper_limit_float(base), "{base}");
        }
    }
    /// splitmix64: the same budgets and prices on every run.
    fn mix(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// An order sized by a budget never costs more than the budget, commission included, and
    /// one more lot would: for budgets and prices made at random, under every kind of
    /// commission (tables of the shape of the brokers', costs.md §3), `lots_within` gives the
    /// largest count whose total is within the budget. The first is what keeps a BUY inside
    /// what an operation may spend; the totals of the counts above it are looked at one by
    /// one, not taken from the rule that the total never falls.
    #[test]
    fn an_order_sized_by_a_budget_is_within_it_and_one_more_lot_is_not() {
        const TIERS: &[(u32, u32)] = &[
            (50_000, 55),
            (100_000, 99),
            (200_000, 115),
            (500_000, 275),
            (1_000_000, 535),
        ];
        let kinds = [
            (Fees::Rate, 0.0),
            (Fees::Rate, 0.00495),
            (
                Fees::Tiered {
                    tiers: TIERS,
                    beyond: 1_100,
                },
                0.0,
            ),
            (
                Fees::RateMin {
                    rate: Decimal::from_parts(88, 0, 0, false, 5),
                    min: Decimal::from_parts(88, 0, 0, false, 0),
                },
                0.0,
            ),
            (
                Fees::TieredRate {
                    tiers: TIERS,
                    rate: Decimal::from_parts(99, 0, 0, false, 5),
                    add: 99,
                    cap: 4_059,
                },
                0.0,
            ),
        ];
        let mut state = 0xb0d9e7;
        let (mut cases, mut bought) = (0, 0);
        for (fees, commission_rate) in kinds {
            let costs = Costs {
                commission_rate,
                slippage_bps: 0.0,
                withholding_tax: false,
            };
            let mut engine = Engine::new(Decimal::from(1_000_000), costs, 100).unwrap();
            engine.fees = fees;
            for _ in 0..4_000 {
                // A lot of 100 shares at 1 to 30,000 yen (tenths of a yen too), and a budget
                // from nothing to 6,000,000 yen, on a tier's edge now and then.
                let gross =
                    Decimal::new((mix(&mut state) % 300_000) as i64 + 10, 1) * Decimal::from(100);
                let budget = match mix(&mut state) % 8 {
                    0 => Decimal::from(TIERS[(mix(&mut state) % 5) as usize].0),
                    1 => Decimal::ZERO,
                    2 => gross * Decimal::from(mix(&mut state) % 40),
                    _ => Decimal::new((mix(&mut state) % 600_000_000) as i64, 2),
                };
                let lots = engine.lots_within(budget, gross).unwrap();
                let total = |n: u64| engine.order_total(gross, n).unwrap();
                assert!(total(lots) <= budget, "{fees:?} {budget} {gross}: {lots}");
                for more in lots + 1..=lots + 40 {
                    assert!(
                        total(more) > budget,
                        "{fees:?} {budget} {gross}: {lots}, but {more} lots are within it"
                    );
                }
                cases += 1;
                bought += usize::from(lots > 0);
            }
        }
        // Most budgets buy something: the property is not about empty orders.
        assert!(bought * 2 > cases, "{bought} of {cases}");
    }
}
