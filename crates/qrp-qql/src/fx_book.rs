//! The book of a position of the FX trial: the lots it is made of, the legs they were closed
//! in, and the series (one trade) they come to when nothing is held (docs/spec/qql.md 2.11d).
//!
//! The book knows no signal and no series of bars. It is given a bar's quotes and what the
//! rules said, and gives back the fills: what [`crate::fx_trial`] followed with one position
//! of one unit, it follows with lots. A book of one lot of 1 that is closed whole gives the
//! return the position gave, bit for bit ([`Series::ratio`]).

use crate::fx_trial::{Basis, Side};

/// The most lots held at once (user decision 2026-12-20, "ロット上限 8").
pub const MAX_LOTS: usize = 8;

/// Quantities are multiples of the first entry (1). What is left below this is nothing.
const DUST: f64 = 1e-9;

/// Why a leg was closed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LegReason {
    /// The lot's stop was reached inside a bar.
    Stop,
    /// The lot's take-profit was reached inside a bar.
    Take,
    /// The close of a bar was at or beyond the lot's stop looked at by the close.
    StopClose,
    /// The same of its take-profit.
    TakeClose,
    /// The exit condition: everything held.
    Exit,
    /// The lot was held for its most bars.
    MaxBars,
    /// The trade was held for its most bars (`max_bars_all`): everything held.
    MaxBarsAll,
    /// The time of day the query closes what is held at.
    Time,
    /// A partial close (`scale_out`): the oldest lots first.
    ScaleOut,
    /// The stop of the whole position (a ratio of the average entry price) was reached.
    StopAll,
    /// The take-profit of the whole position was reached.
    TakeAll,
}

/// A part of the position that was entered at one fill, with the levels it is looked at by.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Lot {
    /// The place of the lot in its trade: 0 for the first entry.
    pub id: usize,
    /// What of it is held, in units of the first entry.
    pub qty: f64,
    /// What it was entered with.
    pub entered: f64,
    pub entry_bar: usize,
    pub entry_price: f64,
    pub stop: Option<f64>,
    pub take: Option<f64>,
    pub stop_close: Option<f64>,
    pub take_close: Option<f64>,
    /// The price the close reaches for the stop to move to the entry price.
    pub breakeven: Option<f64>,
    /// Whether the stop has been moved.
    pub moved: bool,
    /// The most bars the lot is held for (counting the one it was entered at).
    pub max_bars: Option<usize>,
    /// The entry was a limit order's fill (at its price, no slippage).
    pub by_limit: bool,
    /// The bar the entry was decided at the close of.
    pub decided: Option<usize>,
}

/// A closing fill of a lot: all of it or a part.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Leg {
    pub lot: usize,
    pub qty: f64,
    pub entry_bar: usize,
    pub entry_price: f64,
    pub exit_bar: usize,
    pub exit_price: f64,
    pub reason: LegReason,
    /// The prices the lot's stop and take-profit stood at when it was closed.
    pub stop: Option<f64>,
    pub take: Option<f64>,
    /// Whether the lot's stop was moved while it was held.
    pub moved: bool,
    /// What told which of a stop and a take-profit was reached first, when the bar reached
    /// both.
    pub order: Option<Basis>,
    /// The commission of a fill, as a share of its price: paid at the lot's entry and at this
    /// exit, for the quantity of the leg.
    pub fee: f64,
    /// What holding the lot cost, as a share of its entry price.
    pub carry: f64,
}

impl Leg {
    /// The return of a unit of the lot on its entry price, as `Trade::outcome` gives it.
    pub fn outcome(&self, side: Side) -> f64 {
        let moved = match side {
            Side::Long => self.exit_price / self.entry_price - 1.0,
            Side::Short => 1.0 - self.exit_price / self.entry_price,
        };
        if self.fee == 0.0 && self.carry == 0.0 {
            return moved;
        }
        let commission = self.fee * (self.entry_price + self.exit_price);
        if self.carry == 0.0 {
            return moved - commission / self.entry_price;
        }
        moved - commission / self.entry_price - self.carry
    }
}

/// One trade: everything from the first entry to the bar nothing was held after.
#[derive(Clone, PartialEq, Debug)]
pub struct Series {
    pub side: Side,
    pub legs: Vec<Leg>,
    /// What was entered, the lots' quantities added.
    pub entered: f64,
    /// The most held at once.
    pub max_qty: f64,
    /// The lots entered.
    pub lots: usize,
    /// How the first lot was entered ([`Lot::by_limit`], [`Lot::decided`]).
    pub by_limit: bool,
    pub decided: Option<usize>,
    /// The lots still held: empty once the trade is over ([`Book::so_far`] has them).
    pub open: Vec<Lot>,
}

impl Series {
    /// The return of the trade: what its fills gained net of costs, over what was put in at
    /// the entry prices (the quantity of each leg times its lot's entry price). Each leg's
    /// return counts for the price it was bought at, so the sign of the return is the sign of
    /// the money won or lost (a lot bought at 110 weighs more than one bought at 100).
    pub fn ratio(&self) -> f64 {
        // One fill is one return, as a position of one lot gave it (not a product and a quotient
        // that may differ in the last bit).
        if let [leg] = self.legs.as_slice() {
            return leg.outcome(self.side);
        }
        let (gained, put_in) = self
            .legs
            .iter()
            .map(|leg| {
                let weight = leg.qty * leg.entry_price;
                (weight * leg.outcome(self.side), weight)
            })
            .fold((0.0, 0.0), |(g, p), (a, b)| (g + a, p + b));
        gained / put_in
    }
}

/// What a bar's quotes did to the held lots, and what the close decided.
#[derive(Clone, Copy, Debug)]
pub struct Quotes {
    /// The quotes of the side a position leaves by: its open, high, low and close.
    pub bar: [f64; 4],
}

/// The levels a book's bars are asked about together ([`Book::reach_probe`]).
#[derive(Clone, Copy)]
pub struct ReachProbe {
    stop: f64,
    take: f64,
    sign: f64,
    long: bool,
    /// No level is held: no bar reaches one.
    none: bool,
}

impl ReachProbe {
    /// Whether any of the bars (their highs and their lows, the same number of each) reaches a level: the
    /// answer of [`Book::reaches`] of each bar, put together without looking at where the first is.
    #[inline(always)]
    pub fn any<const N: usize>(&self, high: &[f64; N], low: &[f64; N]) -> bool {
        if self.none {
            return false;
        }
        let (adverse, favourable) = if self.long { (low, high) } else { (high, low) };
        let mut reached = false;
        for i in 0..N {
            reached |= ((self.stop - adverse[i]) * self.sign >= 0.0)
                | ((favourable[i] - self.take) * self.sign >= 0.0);
        }
        reached
    }
}

/// What was said at the close of a bar, for the next bar's open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Decision {
    /// The lots closed whole, with the reason each is labelled by (all of them when the
    /// whole position is closed).
    pub lots: Vec<(usize, LegReason)>,
    /// The quantity of the partial close, and the stages (statements) it comes from.
    pub scale_out: f64,
    pub stages: Vec<usize>,
    /// A lot to be added, of this quantity.
    pub add: Option<f64>,
}

/// What the rules say at the close of a bar.
#[derive(Clone, Debug, Default)]
pub struct Said {
    /// `exit(cond)` was true.
    pub exit: bool,
    /// The time of day the query closes what is held at.
    pub flat: bool,
    /// The most bars the trade is held for (`max_bars_all`).
    pub max_bars_all: Option<usize>,
    /// The `scale_out` statements whose condition is true, by their place, with their
    /// quantity. A statement fires once in a trade.
    pub scale_out: Vec<(usize, f64)>,
    /// `add(cond, qty)` is true: its quantity.
    pub add: Option<f64>,
}

/// A fill that closes: when, at what price, why.
#[derive(Clone, Copy)]
struct Fill {
    bar: usize,
    price: f64,
    reason: LegReason,
    order: Option<Basis>,
}

/// The lists of a trade that ended, kept for the next one.
#[derive(Default)]
pub struct Spare {
    lots: Vec<Lot>,
    legs: Vec<Leg>,
}

impl Spare {
    /// What a trade that ended leaves: its series (read already) and its list of lots.
    pub fn keep(&mut self, series: Series, lots: Vec<Lot>) {
        self.legs = series.legs;
        self.lots = lots;
    }
}

/// The lots of a held position of one side.
#[derive(Clone, Debug)]
pub struct Book {
    side: Side,
    lots: Vec<Lot>,
    legs: Vec<Leg>,
    entered: f64,
    first_bar: usize,
    by_limit: bool,
    decided: Option<usize>,
    max_qty: f64,
    next_id: usize,
    /// Stages (`scale_out` statements) that fired in this trade.
    fired: u32,
    /// The stop and the take-profit of the whole position, as ratios of the average entry.
    stop_all: Option<f64>,
    take_all: Option<f64>,
    /// The entry was a limit order filled inside its bar: that bar's range holds what was
    /// before the fill.
    fresh: bool,
    /// One lot, with no level of the whole position, no level looked at by the close, from the
    /// entry on (see [`Book::steady`]): set when the trade is opened, cleared when a lot is added. Such a level is
    /// never made later (a stop is only moved).
    steady: bool,
}

impl Book {
    /// A trade begun with `lot` (its `id` is set to 0).
    pub fn open(side: Side, lot: Lot, stop_all: Option<f64>, take_all: Option<f64>) -> Book {
        Book::open_in(side, lot, stop_all, take_all, Spare::default())
    }

    /// The same, in the lists of a trade that ended ([`Book::finish_keeping`], [`Spare`]):
    /// a trial opens thousands of trades, and a list each is two heap allocations each.
    pub fn open_in(
        side: Side,
        lot: Lot,
        stop_all: Option<f64>,
        take_all: Option<f64>,
        spare: Spare,
    ) -> Book {
        let Spare { mut lots, mut legs } = spare;
        lots.clear();
        legs.clear();
        let mut lot = lot;
        lot.id = 0;
        lot.entered = lot.qty;
        let steady = stop_all.is_none()
            && take_all.is_none()
            && lot.stop_close.is_none()
            && lot.take_close.is_none();
        Book {
            steady,
            side,
            first_bar: lot.entry_bar,
            by_limit: lot.by_limit,
            decided: lot.decided,
            entered: lot.qty,
            max_qty: lot.qty,
            next_id: 1,
            lots: {
                lots.push(lot);
                lots
            },
            legs,
            fired: 0,
            stop_all,
            take_all,
            fresh: false,
        }
    }

    /// Marks that the first bar's range is not all after the entry (a limit order filled
    /// inside it): only the stops are looked at in it, and not at its open.
    pub fn fresh(mut self) -> Book {
        self.fresh = true;
        self
    }

    pub fn side(&self) -> Side {
        self.side
    }

    pub fn lots(&self) -> &[Lot] {
        &self.lots
    }

    /// What is held.
    pub fn held(&self) -> f64 {
        self.lots.iter().map(|lot| lot.qty).sum()
    }

    pub fn is_flat(&self) -> bool {
        self.lots.is_empty()
    }

    /// The average of the entry prices of what is held, by the quantities held.
    pub fn average_entry(&self) -> f64 {
        let held = self.held();
        self.lots
            .iter()
            .map(|lot| lot.qty * lot.entry_price)
            .sum::<f64>()
            / held
    }

    /// Whether a lot can be added.
    pub fn can_add(&self) -> bool {
        !self.lots.is_empty() && self.lots.len() < MAX_LOTS
    }

    /// Adds a lot (its `id` is set); `false` when [`MAX_LOTS`] are held, or nothing is.
    pub fn add(&mut self, lot: Lot) -> bool {
        if !self.can_add() {
            return false;
        }
        let mut lot = lot;
        lot.id = self.next_id;
        lot.entered = lot.qty;
        self.next_id += 1;
        self.entered += lot.qty;
        self.lots.push(lot);
        self.steady = false;
        self.max_qty = self.max_qty.max(self.held());
        true
    }

    /// The trade, once nothing is held.
    pub fn finish(self) -> Series {
        self.finish_keeping().0
    }

    /// The trade, and the list of lots it held (empty), for the next trade to use.
    pub fn finish_keeping(self) -> (Series, Vec<Lot>) {
        assert!(self.lots.is_empty(), "a trade that is still held");
        let series = Series {
            side: self.side,
            legs: self.legs,
            entered: self.entered,
            max_qty: self.max_qty,
            lots: self.next_id,
            by_limit: self.by_limit,
            decided: self.decided,
            open: Vec::new(),
        };
        (series, self.lots)
    }

    /// The trade as it stands, its lots still held included (for the calls of a trade that is
    /// not over).
    pub fn so_far(&self) -> Series {
        Series {
            side: self.side,
            legs: self.legs.clone(),
            entered: self.entered,
            max_qty: self.max_qty,
            lots: self.next_id,
            by_limit: self.by_limit,
            decided: self.decided,
            open: self.lots.clone(),
        }
    }

    /// The quantity a decision closes: its lots whole and its partial close.
    pub fn closing(&self, decision: &Decision) -> f64 {
        let whole: f64 = self
            .lots
            .iter()
            .filter(|lot| decision.lots.iter().any(|(id, _)| *id == lot.id))
            .map(|lot| lot.qty)
            .sum();
        whole + decision.scale_out
    }

    /// Whether any level is held for a bar to reach: a lot's stop or take-profit, or the whole
    /// position's. A bar looks at nothing when none is ([`Book::inside`] fills nothing).
    #[inline]
    pub fn has_levels(&self) -> bool {
        self.stop_all.is_some()
            || self.take_all.is_some()
            || self
                .lots
                .iter()
                .any(|lot| lot.stop.is_some() || lot.take.is_some())
    }

    /// Whether the bar `quotes` (open, high, low, close of the side the position leaves by) may
    /// fill anything ([`Book::inside`]): `false` only for one lot with no level of the whole
    /// position whose stop and take-profit the bar's range does not reach (nearly every bar of
    /// such a trial), so that a bar which is not asked about fills nothing. A bar that opens
    /// beyond a level has its range beyond it too. `true` when it is not known.
    #[inline]
    pub fn reaches(&self, quotes: &Quotes) -> bool {
        let ([lot], None, None) = (self.lots.as_slice(), self.stop_all, self.take_all) else {
            return true;
        };
        let [_, high, low, _] = quotes.bar;
        let (adverse, favourable, sign) = match self.side {
            Side::Long => (low, high, 1.0),
            Side::Short => (high, low, -1.0),
        };
        lot.stop.is_some_and(|s| (s - adverse) * sign >= 0.0)
            || (!self.fresh && lot.take.is_some_and(|t| (favourable - t) * sign >= 0.0))
    }

    /// What a run of bars may be asked all at once whether any of them [`Book::reaches`] (the same answer as
    /// asking of each bar, which a bar passed with [`Book::settle`] is asked of): `None` when that is not
    /// known (a book of several lots or with a level of the whole position, whose answer is `true` for every bar,
    /// or a position whose first bar is not passed yet, whose take-profit that bar does not look at). The stop
    /// and the take-profit of the lot are NaN where it has none (a NaN is reached by no price).
    #[inline]
    pub fn reach_probe(&self) -> Option<ReachProbe> {
        if !self.has_levels() {
            return Some(ReachProbe {
                stop: f64::NAN,
                take: f64::NAN,
                sign: 1.0,
                long: matches!(self.side, Side::Long),
                none: true,
            });
        }
        let ([lot], None, None) = (self.lots.as_slice(), self.stop_all, self.take_all) else {
            return None;
        };
        if self.fresh {
            return None;
        }
        let long = matches!(self.side, Side::Long);
        Some(ReachProbe {
            stop: lot.stop.unwrap_or(f64::NAN),
            take: lot.take.unwrap_or(f64::NAN),
            sign: if long { 1.0 } else { -1.0 },
            long,
            none: false,
        })
    }

    /// Whether the book is of one lot with no level of the whole position and no level looked at by the
    /// close: a bar that its stop and take-profit ([`Book::reaches`]) do not reach changes nothing
    /// but [`Book::settle`], unless the rules close it (the exit, the hours), the stops are moved (a trail or a
    /// breakeven) or the signal is unknown.
    #[inline]
    pub fn steady(&self) -> bool {
        self.steady
    }

    /// Whether any lot has a stop ([`Book::move_stops`] moves nothing when none has).
    #[inline]
    pub fn has_stop(&self) -> bool {
        self.lots.iter().any(|lot| lot.stop.is_some())
    }

    /// A bar passed with no level to look at ([`Book::has_levels`]): the first bar's range of a
    /// limit order's fill is not looked at later either.
    #[inline]
    pub fn settle(&mut self) {
        self.fresh = false;
    }

    /// The legs so far.
    pub fn legs(&self) -> &[Leg] {
        &self.legs
    }

    /// The stop and the take-profit of the whole position, as prices.
    fn all_levels(&self) -> (Option<f64>, Option<f64>) {
        let away = match self.side {
            Side::Long => -1.0,
            Side::Short => 1.0,
        };
        if self.stop_all.is_none() && self.take_all.is_none() {
            return (None, None);
        }
        let average = self.average_entry();
        (
            self.stop_all.map(|d| average * (1.0 + away * d)),
            self.take_all.map(|d| average * (1.0 - away * d)),
        )
    }

    fn close(
        &mut self,
        at: usize,
        qty: f64,
        fill: Fill,
        costs: (f64, &dyn Fn(usize, usize) -> f64),
    ) {
        let Fill {
            bar,
            price,
            reason,
            order,
        } = fill;
        let lot = &mut self.lots[at];
        let qty = qty.min(lot.qty);
        self.legs.push(Leg {
            lot: lot.id,
            qty,
            entry_bar: lot.entry_bar,
            entry_price: lot.entry_price,
            exit_bar: bar,
            exit_price: price,
            reason,
            stop: lot.stop,
            take: lot.take,
            moved: lot.moved,
            order,
            fee: costs.0,
            carry: costs.1(lot.entry_bar, bar),
        });
        lot.qty -= qty;
        if lot.qty < DUST {
            self.lots.remove(at);
        }
    }

    /// Follows the bar `bar` of the quotes the position leaves by (`quotes`): the levels
    /// reached inside it fill (a bar that opens beyond a level fills it at its open, the
    /// stops first; one whose range reached stops and take-profits both fills the kind
    /// reached first, `first` telling which, and the other kind is not looked at in this
    /// bar). `leave`: what a fill that leaves at a price comes to with the slippage.
    /// `costs`: the commission of a fill and the cost of holding a lot from a bar to a bar.
    #[inline]
    pub fn inside(
        &mut self,
        bar: usize,
        quotes: Quotes,
        leave: &dyn Fn(f64) -> f64,
        first: &dyn Fn(f64, f64) -> (bool, Basis),
        costs: (f64, &dyn Fn(usize, usize) -> f64),
    ) {
        if let ([lot], None, None) = (self.lots.as_slice(), self.stop_all, self.take_all) {
            // One lot with no level of the whole position (what a trial of one position holds
            // for nearly every bar): the same fills as `inside_many`, without its lists.
            let fresh = std::mem::take(&mut self.fresh);
            let [open, high, low, _] = quotes.bar;
            let sign = match self.side {
                Side::Long => 1.0,
                Side::Short => -1.0,
            };
            let (adverse, favourable) = match self.side {
                Side::Long => (low, high),
                Side::Short => (high, low),
            };
            let reaches_stop = |price: f64, level: f64| (level - price) * sign >= 0.0;
            let reaches_take = |price: f64, level: f64| (price - level) * sign >= 0.0;
            let (stop, take) = (lot.stop, lot.take.filter(|_| !fresh));
            if !fresh {
                if stop.is_some_and(|s| reaches_stop(open, s)) {
                    self.close_whole(bar, leave(open), LegReason::Stop, None, costs);
                    return;
                }
                if take.is_some_and(|t| reaches_take(open, t)) {
                    self.close_whole(bar, open, LegReason::Take, None, costs);
                    return;
                }
            }
            let stop = stop.filter(|&s| reaches_stop(adverse, s));
            let take = take.filter(|&t| reaches_take(favourable, t));
            match (stop, take) {
                (None, None) => {}
                (Some(s), None) => self.close_whole(bar, leave(s), LegReason::Stop, None, costs),
                (None, Some(t)) => self.close_whole(bar, t, LegReason::Take, None, costs),
                (Some(s), Some(t)) => {
                    let (stop_first, basis) = first(s, t);
                    if stop_first {
                        self.close_whole(bar, leave(s), LegReason::Stop, Some(basis), costs);
                    } else {
                        self.close_whole(bar, t, LegReason::Take, Some(basis), costs);
                    }
                }
            }
            return;
        }
        self.inside_many(bar, quotes, leave, first, costs);
    }

    /// Closes the first lot whole.
    fn close_whole(
        &mut self,
        bar: usize,
        price: f64,
        reason: LegReason,
        order: Option<Basis>,
        costs: (f64, &dyn Fn(usize, usize) -> f64),
    ) {
        let qty = self.lots[0].qty;
        self.close(
            0,
            qty,
            Fill {
                bar,
                price,
                reason,
                order,
            },
            costs,
        );
    }

    #[inline(never)]
    fn inside_many(
        &mut self,
        bar: usize,
        quotes: Quotes,
        leave: &dyn Fn(f64) -> f64,
        first: &dyn Fn(f64, f64) -> (bool, Basis),
        costs: (f64, &dyn Fn(usize, usize) -> f64),
    ) {
        let fresh = std::mem::take(&mut self.fresh);
        let [open, high, low, _] = quotes.bar;
        let sign = match self.side {
            Side::Long => 1.0,
            Side::Short => -1.0,
        };
        let (adverse, favourable) = match self.side {
            Side::Long => (low, high),
            Side::Short => (high, low),
        };
        let reaches_stop = |price: f64, level: f64| (level - price) * sign >= 0.0;
        let reaches_take = |price: f64, level: f64| (price - level) * sign >= 0.0;
        // The stop-kind levels, nearest to the open first (a long's highest): a lot's, or
        // the whole position's (`None`).
        let (all_stop, all_take) = self.all_levels();
        let mut stops: Vec<(f64, Option<usize>)> = self
            .lots
            .iter()
            .filter_map(|lot| lot.stop.map(|s| (s, Some(lot.id))))
            .chain(all_stop.map(|s| (s, None)))
            .collect();
        stops.sort_by(|a, b| (b.0 * sign).total_cmp(&(a.0 * sign)));
        let mut takes: Vec<(f64, Option<usize>)> = if fresh {
            Vec::new()
        } else {
            self.lots
                .iter()
                .filter_map(|lot| lot.take.map(|t| (t, Some(lot.id))))
                .chain(all_take.map(|t| (t, None)))
                .collect()
        };
        takes.sort_by(|a, b| (a.0 * sign).total_cmp(&(b.0 * sign)));
        let fill = |book: &mut Book,
                    (_, whom): (f64, Option<usize>),
                    price: f64,
                    reason: LegReason,
                    order: Option<Basis>| {
            match whom {
                Some(id) => {
                    if let Some(at) = book.lots.iter().position(|lot| lot.id == id) {
                        let qty = book.lots[at].qty;
                        book.close(
                            at,
                            qty,
                            Fill {
                                bar,
                                price,
                                reason,
                                order,
                            },
                            costs,
                        );
                    }
                }
                None => {
                    let reason = match reason {
                        LegReason::Stop => LegReason::StopAll,
                        LegReason::Take => LegReason::TakeAll,
                        other => other,
                    };
                    while !book.lots.is_empty() {
                        let qty = book.lots[0].qty;
                        book.close(
                            0,
                            qty,
                            Fill {
                                bar,
                                price,
                                reason,
                                order,
                            },
                            costs,
                        );
                    }
                }
            }
        };
        if !fresh {
            let gapped: Vec<_> = stops
                .iter()
                .filter(|(s, _)| reaches_stop(open, *s))
                .copied()
                .collect();
            for level in gapped {
                fill(self, level, leave(open), LegReason::Stop, None);
            }
            let gapped: Vec<_> = takes
                .iter()
                .filter(|(t, _)| reaches_take(open, *t))
                .copied()
                .collect();
            for level in gapped {
                fill(self, level, open, LegReason::Take, None);
            }
            if self.lots.is_empty() {
                return;
            }
            stops.retain(|(_, whom)| whom.is_none_or(|id| self.lots.iter().any(|l| l.id == id)));
            takes.retain(|(_, whom)| whom.is_none_or(|id| self.lots.iter().any(|l| l.id == id)));
        }
        let stops: Vec<_> = stops
            .into_iter()
            .filter(|(s, _)| reaches_stop(adverse, *s))
            .collect();
        let takes: Vec<_> = takes
            .into_iter()
            .filter(|(t, _)| reaches_take(favourable, *t))
            .collect();
        let (stop_first, order) = match (stops.first(), takes.first()) {
            (Some(&(s, _)), Some(&(t, _))) => {
                let (stop_first, basis) = first(s, t);
                (stop_first, Some(basis))
            }
            (Some(_), None) => (true, None),
            (None, Some(_)) => (false, None),
            (None, None) => return,
        };
        if stop_first {
            for (level, whom) in stops {
                fill(self, (level, whom), leave(level), LegReason::Stop, order);
            }
        } else {
            for (level, whom) in takes {
                fill(self, (level, whom), level, LegReason::Take, order);
            }
        }
    }

    /// What the rules said at the close of bar `bar` (`close`: the side's quote). The whole
    /// position's exit closes every lot; else the lots that met a rule of their own by the
    /// close or by their most bars close; then the partial close of what is left (a
    /// statement fires once in a trade); then the lot to add, when something is left.
    /// A lot is labelled by the first of: its stop or take-profit looked at by the close,
    /// the exit, its most bars, the trade's most bars, the time of day. Nothing is changed:
    /// [`Book::fill`] does it at the next open.
    #[inline]
    pub fn at_close(&self, bar: usize, close: f64, said: &Said) -> Decision {
        let sign = match self.side {
            Side::Long => 1.0,
            Side::Short => -1.0,
        };
        let whole = if said.exit {
            Some(LegReason::Exit)
        } else if said
            .max_bars_all
            .is_some_and(|most| bar - self.first_bar + 1 >= most)
        {
            Some(LegReason::MaxBarsAll)
        } else if said.flat {
            Some(LegReason::Time)
        } else {
            None
        };
        let label = |lot: &Lot| {
            if lot.stop_close.is_some_and(|s| (s - close) * sign >= 0.0) {
                Some(LegReason::StopClose)
            } else if lot.take_close.is_some_and(|t| (close - t) * sign >= 0.0) {
                Some(LegReason::TakeClose)
            } else if said.exit {
                Some(LegReason::Exit)
            } else if lot
                .max_bars
                .is_some_and(|most| bar - lot.entry_bar + 1 >= most)
            {
                Some(LegReason::MaxBars)
            } else {
                whole
            }
        };
        let mut lots = Vec::new();
        let mut left = 0.0;
        for lot in &self.lots {
            match label(lot) {
                Some(reason) => lots.push((lot.id, reason)),
                None => left += lot.qty,
            }
        }
        if said.scale_out.is_empty() && said.add.is_none() {
            // Nothing to part or to add (nearly every bar held): the lots that met a rule.
            return Decision {
                lots,
                scale_out: 0.0,
                stages: Vec::new(),
                add: None,
            };
        }
        self.parted(said, lots, left)
    }

    /// What [`Book::at_close`] says of a book of one lot when the rules have no statement of
    /// lots (no partial close, no lot to add, no most bars of the trade): the reason the
    /// lot closes by, if it does. A bar's look at a position that nothing closes is this and
    /// no more, so it makes no [`Said`] and no [`Decision`].
    #[inline]
    pub fn plain_label(&self, bar: usize, close: f64, exit: bool, flat: bool) -> Option<LegReason> {
        let [lot] = self.lots.as_slice() else {
            return None;
        };
        let sign = match self.side {
            Side::Long => 1.0,
            Side::Short => -1.0,
        };
        if lot.stop_close.is_some_and(|s| (s - close) * sign >= 0.0) {
            Some(LegReason::StopClose)
        } else if lot.take_close.is_some_and(|t| (close - t) * sign >= 0.0) {
            Some(LegReason::TakeClose)
        } else if exit {
            Some(LegReason::Exit)
        } else if lot
            .max_bars
            .is_some_and(|most| bar - lot.entry_bar + 1 >= most)
        {
            Some(LegReason::MaxBars)
        } else if flat {
            Some(LegReason::Time)
        } else {
            None
        }
    }

    /// The part of [`Book::at_close`] after the lots that close whole: the partial close of
    /// the `left` quantity, and the lot to add.
    #[inline(never)]
    fn parted(&self, said: &Said, lots: Vec<(usize, LegReason)>, left: f64) -> Decision {
        let mut scale_out = 0.0;
        let mut stages = Vec::new();
        for &(stage, qty) in &said.scale_out {
            if self.fired >> stage & 1 == 0 && scale_out < left - DUST {
                scale_out += qty;
                stages.push(stage);
            }
        }
        let scale_out = scale_out.min(left);
        let flat = left - scale_out < DUST;
        // A bar that closes anything does not add: closing and entering again at the same
        // open would pay the costs twice for a position that is only resized.
        let closes = !lots.is_empty() || scale_out > 0.0;
        Decision {
            lots,
            scale_out,
            stages,
            add: said.add.filter(|_| !flat && !closes && self.can_add()),
        }
    }

    /// Fills a decision at the open of the next bar (`bar`), at `price` (what leaving costs
    /// with the slippage). The lot to add is not made here: the caller enters it ([`Book::add`])
    /// at its own price.
    pub fn fill(
        &mut self,
        decision: &Decision,
        bar: usize,
        price: f64,
        costs: (f64, &dyn Fn(usize, usize) -> f64),
    ) {
        for &(id, reason) in &decision.lots {
            if let Some(at) = self.lots.iter().position(|lot| lot.id == id) {
                let qty = self.lots[at].qty;
                self.close(
                    at,
                    qty,
                    Fill {
                        bar,
                        price,
                        reason,
                        order: None,
                    },
                    costs,
                );
            }
        }
        let mut rest = decision.scale_out;
        while rest > DUST && !self.lots.is_empty() {
            let qty = self.lots[0].qty.min(rest);
            self.close(
                0,
                qty,
                Fill {
                    bar,
                    price,
                    reason: LegReason::ScaleOut,
                    order: None,
                },
                costs,
            );
            rest -= qty;
        }
        for stage in &decision.stages {
            self.fired |= 1 << stage;
        }
    }

    /// Moves the stops of the lots held, by the close of a bar, for the bars after it: only
    /// towards the price (a long's up), never to the close or beyond it, and not by less than
    /// `step` of the lot's entry price. `trail`: the distance the stop trails the close by.
    pub fn move_stops(&mut self, close: f64, trail: Option<f64>, step: f64) {
        let sign = match self.side {
            Side::Long => 1.0,
            Side::Short => -1.0,
        };
        for lot in &mut self.lots {
            let Some(stop) = lot.stop else { continue };
            let trailed = trail.map(|d| close * (1.0 - sign * d));
            let evened = lot
                .breakeven
                .filter(|at| (close - at) * sign >= 0.0)
                .map(|_| lot.entry_price);
            let nearest = [trailed, evened]
                .into_iter()
                .flatten()
                .filter(|to| (close - to) * sign > 0.0)
                .fold(
                    stop,
                    |best, to| if (to - best) * sign > 0.0 { to } else { best },
                );
            let moved = (nearest - stop) * sign;
            if moved > 0.0 && moved >= step * lot.entry_price {
                lot.stop = Some(nearest);
                lot.moved = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// splitmix64: the same on every machine, no dependency.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }

        /// A price near 100, in steps of 0.5.
        fn price(&mut self) -> f64 {
            100.0 + (self.next() % 21) as f64 * 0.5 - 5.0
        }

        fn maybe(&mut self, price: impl FnOnce(&mut Rng) -> f64) -> Option<f64> {
            (!self.next().is_multiple_of(3)).then(|| price(self))
        }
    }

    fn lot(rng: &mut Rng, side: Side) -> Lot {
        let entry = 100.0;
        let (below, above) = (
            |r: &mut Rng| 95.0 + (r.next() % 9) as f64,
            |r: &mut Rng| 100.0 + (r.next() % 9) as f64,
        );
        let (stop, take) = match side {
            Side::Long => (rng.maybe(below), rng.maybe(above)),
            Side::Short => (rng.maybe(above), rng.maybe(below)),
        };
        Lot {
            id: 0,
            qty: 1.0,
            entered: 1.0,
            entry_bar: 3,
            entry_price: entry,
            stop,
            take,
            stop_close: rng.maybe(|r| r.price()),
            take_close: rng.maybe(|r| r.price()),
            breakeven: None,
            moved: false,
            max_bars: (rng.next().is_multiple_of(4)).then(|| 4 + (rng.next() % 3) as usize),
            by_limit: false,
            decided: None,
        }
    }

    /// The one-lot path of a bar's look is what the general one gives, on every bar, level,
    /// side and kind of entry (a limit order's, which looks only at the stops).
    #[test]
    fn the_look_at_one_lot_is_what_the_look_at_lots_gives() {
        let mut rng = Rng(20_261_220);
        let hold = |from: usize, to: usize| 0.0001 * (to - from) as f64;
        let costs: (f64, &dyn Fn(usize, usize) -> f64) = (0.001, &hold);
        let mut reached = [0usize; 3];
        let mut skipped = 0;
        let mut missed = 0;
        for _ in 0..20_000 {
            let side = if rng.next().is_multiple_of(2) {
                Side::Long
            } else {
                Side::Short
            };
            let mut book = Book::open(side, lot(&mut rng, side), None, None);
            if rng.next().is_multiple_of(5) {
                book = book.fresh();
            }
            let before = book.clone();
            let mut other = book.clone();
            let (a, b) = (rng.price(), rng.price());
            let (open, close) = (rng.price(), rng.price());
            let bar = [
                open,
                a.max(b).max(open).max(close),
                a.min(b).min(open).min(close),
                close,
            ];
            let stop_first = rng.next().is_multiple_of(2);
            let leave = |price: f64| price * 0.999;
            let first = |_: f64, _: f64| (stop_first, Basis::StopFirst);
            book.inside(4, Quotes { bar }, &leave, &first, costs);
            other.inside_many(4, Quotes { bar }, &leave, &first, costs);
            assert_eq!(
                format!("{book:?}"),
                format!("{other:?}"),
                "{bar:?} {side:?}"
            );
            // A bar with no level held to reach is not looked at: settling it is the look.
            if !before.has_levels() {
                let mut settled = before.clone();
                settled.settle();
                assert_eq!(format!("{book:?}"), format!("{settled:?}"));
                skipped += 1;
            }
            // A bar whose range reaches no level fills nothing: settling it is the look.
            if !before.reaches(&Quotes { bar }) {
                let mut settled = before.clone();
                settled.settle();
                assert_eq!(format!("{book:?}"), format!("{settled:?}"), "{bar:?}");
                missed += 1;
            }
            // No stop, nothing to move.
            if !book.has_stop() {
                let mut moved = book.clone();
                moved.move_stops(close, Some(0.01), 0.0);
                assert_eq!(format!("{book:?}"), format!("{moved:?}"));
            }
            reached[book.legs().len().min(2)] += 1;
            // What the close says is what the general look says.
            let (exit, flat) = (rng.next().is_multiple_of(5), rng.next().is_multiple_of(7));
            if !book.is_flat() {
                let said = Said {
                    exit,
                    flat,
                    ..Said::default()
                };
                let decision = book.at_close(5, close, &said);
                let plain = book.plain_label(5, close, exit, flat);
                assert_eq!(plain, decision.lots.first().map(|(_, reason)| *reason));
                assert_eq!(
                    decision,
                    Decision {
                        lots: decision.lots.clone(),
                        ..Decision::default()
                    }
                );
            }
        }
        // Both what is closed and what is not, were looked at.
        assert!(reached[0] > 1_000 && reached[1] > 1_000, "{reached:?}");
        assert!(skipped > 500 && missed > 1_000, "{skipped} {missed}");
    }
}
