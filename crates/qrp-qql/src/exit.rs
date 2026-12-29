//! `exit_return(<exit>)`: one position per decision row, bought at the next session's open
//! and sold by the query's Exit (and exit1) as a Preview's engine would sell it
//! (quantity-engine.md §4.2–§4.7, strategy.md §4.5), without cash or other holdings, and
//! with the exit's costs (none unless it gives them) charged as the engine charges them.
//!
//! The position is followed in split-adjusted prices: a price of the position restated per
//! share of day D (the engine restates entry prices, the highest high and per-share
//! snapshots by every split since the fill) is its adjusted price times D's
//! `close / adj_close`. The return is the adjusted opens of the sales over the adjusted
//! open of the fill, weighted by the share of the position each sale sold.

use std::collections::VecDeque;

use qrp_data::{DelistingGate, MarketDays};
use qrp_dsl::{Cell, UNIT};
use qrp_engine::{Decimal, PositionContext, ShareConversion, SnapshotCell};
use qrp_strategy::{ExitCells, ExitRule, Scratch, Track, cell_of};

use crate::instruments::stuck_at_limit;
use crate::run::Day;

/// The lots the position is taken to hold when the exit does not say (two, so that an
/// exit1 sells exactly half, as it does for any even number of lots).
pub const DEFAULT_LOTS: u64 = 2;
/// The lots a position followed without the engine holds when the Strategy gives its exit1 a
/// share of its own other than a half: enough for the share to be rounded to 0.1% (a half
/// needs only two, and is followed as the default is). The lots the engine holds depend on its
/// cash, which this path does not have, so after a consolidation the lots rounded down differ
/// from the engine's (as they do for the default two lots); the sums agree up to that rounding.
pub const RATIO_LOTS: u64 = 1000;

/// A checked exit of a query, with the roots its series are evaluated in.
pub struct Exit {
    pub name: String,
    pub rule: ExitRule,
    /// The last session (counted from the decision day) a sale may fill on; a position
    /// not sold by then has no return.
    pub horizon: usize,
    pub lots: u64,
    /// The fill price over the open, `1 + slippage` (1 without it): the entry price the
    /// rules read, as the engine fills at it.
    pub fill: f64,
    /// The slippage in basis points (0 without costs): the fill price in decimal is the
    /// unadjusted open times `1 + slippage / 10000`, as the engine fills.
    pub slippage_bps: f64,
    /// What the sales keep of their opens over the fill price after the costs (1 without
    /// them).
    pub keep: f64,
    /// The root of each of the rule's columns ([`ExitRule::columns`]).
    pub columns: Vec<usize>,
}

/// The roots of the prices a position is followed by (adjusted open, high and close; the
/// unadjusted close).
#[derive(Clone, Copy, Debug)]
pub struct Prices {
    pub open: usize,
    pub high: usize,
    /// The adjusted low, when an exit reads `position.low_since_entry`.
    pub low: Option<usize>,
    pub close: usize,
    pub raw_close: usize,
    /// The unadjusted open of the fill, for the fill price in decimal as the engine makes it.
    pub raw_open: usize,
    /// The unadjusted high and low, when an exit reads `position.high_since_entry` or
    /// `position.low_since_entry` (the engine follows them in the traded prices).
    pub raw_high: Option<usize>,
    pub raw_low: Option<usize>,
    /// The adjusted low, always: a one-price day (open = high = low = close) is the day a price
    /// limit can keep an order from filling (quantity-engine.md §4.2a).
    pub limit_low: usize,
    /// The session's `adjustment_factor` row (NaN: no row, or a NULL factor, which is 1): the
    /// conversion of the shares the engine makes at that session's open, on a day with a price
    /// row or without.
    pub factor: usize,
}

/// A sale decided at D and filled at the instrument's next open.
#[derive(Clone, Copy)]
pub(crate) enum Sale {
    All,
    /// The first stage: half of the lots held at the open that fills it (after a split of
    /// that open, as the engine counts them), rounded down.
    Stage1,
}

/// The factor a per-share snapshot or track is multiplied by at a session whose adjustment
/// factor row is `factor`, as the engine does it ([`ShareConversion`]). `None` where the
/// shares do not change (no row, a NULL factor, a ratio of 1) or the factor is no ratio.
pub(crate) fn restate_per_share(factor: f64) -> Option<f64> {
    if !factor.is_finite() || factor == 1.0 {
        return None;
    }
    ShareConversion::of(factor)
        .ok()
        .flatten()
        .map(ShareConversion::per_share)
}

/// A position being followed.
#[derive(Clone, Copy)]
pub(crate) struct Held {
    pub(crate) i: u32,
    /// The adjusted price of the fill: its open, with the slippage.
    pub(crate) entry: f64,
    /// What the engine holds of the position, in the prices of the day (a split restates them
    /// as the engine restates them), so that the Exit reads the same bits on every path: the
    /// fill price in decimal (`None` when the open or the slippage is no decimal), and the
    /// highest unadjusted high, lowest unadjusted low and highest unadjusted close since the
    /// fill (NaN before the first, and always for a high or low the rule does not read).
    pub(crate) entry_decimal: Option<Decimal>,
    pub(crate) traded_high: f64,
    pub(crate) traded_low: f64,
    pub(crate) traded_close_high: f64,
    /// The highest adjusted high and the lowest adjusted low since the fill (NaN before
    /// the first).
    pub(crate) high: f64,
    pub(crate) low: f64,
    /// The highest adjusted close since the fill (NaN before the first).
    pub(crate) close_high: f64,
    /// The shares held, counted as the engine counts them: converted at every split (the
    /// whole new shares), the lots being the shares over the trading unit.
    pub(crate) shares: u64,
    /// A conversion left less than a whole share: the engine closes the position out, with no
    /// sale (quantity-engine.md 4.5); the paths that follow it drop it.
    pub(crate) closed: bool,
    /// The raw close over the adjusted one at the last session with a row (NaN before the
    /// first): its change is the split the shares are converted by.
    pub(crate) ratio: f64,
    pub(crate) stage: u8,
    /// The share of the position still held, and what the sales gave at their opens (per
    /// adjusted entry, before their costs).
    pub(crate) held: f64,
    pub(crate) proceeds: f64,
    pub(crate) pending: Option<Sale>,
    /// The sale a one-price day kept from filling, taken off to be decided again at that
    /// day's close: it comes back when that decision cannot be made (the Exit is unknown),
    /// as the engine keeps an order an unknown Exit decides nothing for.
    pub(crate) unfilled: Option<Sale>,
    /// The adjusted close of the last session with a row: the base of the price limits.
    pub(crate) last_close: f64,
}

impl Held {
    /// A position of `lots` lots, bought at the adjusted price `entry`.
    pub(crate) fn new(i: u32, entry: f64, lots: u64, entry_decimal: Option<Decimal>) -> Held {
        Held {
            i,
            entry,
            entry_decimal,
            traded_high: f64::NAN,
            traded_low: f64::NAN,
            traded_close_high: f64::NAN,
            high: f64::NAN,
            low: f64::NAN,
            close_high: f64::NAN,
            shares: lots * UNIT,
            closed: false,
            ratio: f64::NAN,
            stage: 0,
            held: 1.0,
            proceeds: 0.0,
            pending: None,
            unfilled: None,
            last_close: f64::NAN,
        }
    }

    /// The lots held: shares over the trading unit, rounded down.
    pub(crate) fn lots(&self) -> u64 {
        self.shares / UNIT
    }

    /// A session of the position: `ratio` is the raw close over the adjusted one (NaN without a
    /// price row), `factor` the session's `adjustment_factor` row (NaN: none or NULL). A
    /// factor makes the conversion at this open, as the engine makes it, on a day without a
    /// price row too, one factor row at a time (quantity-engine.md §4.5). The fill's session
    /// converts nothing: the position is bought at that open, after the conversions.
    ///
    /// Returns the factor `q / p` the per-share values of the position (its snapshots and
    /// tracks) are restated by (`cell.value *= q / p`) when the shares were converted.
    pub(crate) fn session(&mut self, ratio: f64, factor: f64) -> Option<f64> {
        let first = self.ratio.is_nan();
        if ratio.is_finite() {
            self.ratio = ratio;
        }
        // Almost every row is 1 (no change): not worth a conversion.
        if first || !factor.is_finite() || factor == 1.0 {
            return None;
        }
        let conversion = ShareConversion::of(factor).ok()??;
        self.shares = conversion.shares(self.shares).0 as u64;
        self.closed |= self.shares == 0;
        // The prices per new share, as the engine restates them: the fill price in decimal
        // (price · q / p), the extremes as floats times q / p.
        self.entry_decimal = self.entry_decimal.and_then(|price| conversion.price(price));
        let per_share = conversion.per_share();
        self.traded_high *= per_share;
        self.traded_low *= per_share;
        self.traded_close_high *= per_share;
        Some(per_share)
    }

    /// Sells the first stage at the adjusted `open`: `first_stage_lots` of the lots held now
    /// (a half unless the rule says otherwise, rounded down). A share under one lot (a
    /// consolidation left too few) sells nothing, the order being cancelled as the engine
    /// cancels it; whether it sold.
    pub(crate) fn sell_first_stage(&mut self, open: f64, rule: &ExitRule) -> bool {
        let sold = rule.first_stage_lots(self.lots()) * UNIT;
        if sold == 0 {
            return false;
        }
        let share = self.held * sold as f64 / self.shares as f64;
        self.proceeds += share * open / self.entry;
        self.held -= share;
        self.shares -= sold;
        self.stage = 1;
        true
    }
}

/// The returns of positions of instruments `rows` decided on `days[0]` (bought at the open
/// of `days[1]`), into `out` (by instrument): NaN when not bought (no open on `days[1]`)
/// or not sold by `days[exit.horizon]`. With `span` (`prices.low` is then set), also the
/// highest high and the lowest low of the position over its fill price, minus 1, until the
/// open of its sale (NaN where the return is).
///
/// The positions are followed session by session, all of them together, so that a
/// session's columns are read in instrument order.
pub fn exit_returns(
    days: &VecDeque<Day>,
    rows: &[u32],
    exit: &Exit,
    prices: Prices,
    around: Around<'_>,
    out: &mut [f64],
) -> Followed {
    follow::<false>(days, rows, exit, prices, around, out, &mut [])
}

/// [`exit_returns`] with the highest high and the lowest low of each position into `span`
/// (by instrument; `prices.low` is set).
pub fn exit_returns_span(
    days: &VecDeque<Day>,
    rows: &[u32],
    exit: &Exit,
    prices: Prices,
    around: Around<'_>,
    out: &mut [f64],
    span: &mut [(f64, f64)],
) -> Followed {
    follow::<true>(days, rows, exit, prices, around, out, span)
}

/// What an `exit_return` reads beside the days: the market's days (the days nobody traded) and
/// the delisting notices that leave a position without a value in the answer.
#[derive(Clone, Copy)]
pub struct Around<'a> {
    pub market: Option<&'a MarketDays>,
    pub gate: Option<&'a DelistingGate>,
}

/// What a follow of positions tells besides their returns: how many were bought, and the
/// instruments whose position the answer leaves without a value because a delisting notice
/// touches it (the return is NaN; [`DELISTING`] in `exit_state`).
#[derive(Default)]
pub struct Followed {
    pub bought: u64,
    /// The instruments left without a value, each with the `exit_state` that says why
    /// ([`DELISTING`], [`SUPERVISED`], [`EXIT_AT_DECISION`], [`EXIT_UNKNOWN_AT_DECISION`],
    /// [`CLOSED_BY_CONVERSION`]): the return is NaN.
    pub left: Vec<(u32, f64)>,
}

/// Why the Strategy would not buy instrument `i` on its decision of `days[0]`, as the engine
/// decides it (strategy.md 4.3, population.md rules 9 and 10): supervised ([`SUPERVISED`], by
/// the notices usable then; a supervised holding is not sold for it, so only the decision day
/// counts), or the Exit of the market holds there ([`EXIT_AT_DECISION`]: the Entry admits a
/// purchase only where the Exit does not) or cannot be computed ([`EXIT_UNKNOWN_AT_DECISION`]).
/// A delisting notice usable on the day comes first in the engine and is left to the notice's
/// own rule. `None` when the Strategy would buy.
fn not_bought(exit: &Exit, gate: Option<&DelistingGate>, decision: &Day, i: u32) -> Option<f64> {
    let date = decision.date.0;
    if gate.is_some_and(|g| g.has(i as usize) && g.usable(i as usize, date)) {
        return None;
    }
    if gate.is_some_and(|g| g.has_supervision(i as usize) && g.supervised(i as usize, date)) {
        return Some(SUPERVISED);
    }
    let m = exit.rule.market_exit_column()?;
    let v = &decision.values[exit.columns[m]];
    let v = if v.len() == 1 { v[0] } else { v[i as usize] };
    if crate::run::is_failed(v) {
        Some(EXIT_UNKNOWN_AT_DECISION)
    } else if v.is_finite() && v != 0.0 {
        Some(EXIT_AT_DECISION)
    } else {
        None
    }
}

/// Of the positions of instruments `rows` decided on `days[0]` that are bought (an open on
/// `days[1]`), how many have each of the exit's snapshots unknown on the decision day:
/// added to `unknown` (one count per snapshot), and the number bought is returned. Nothing is
/// followed, nothing changes a return: it reads the snapshots' columns as [`follow`] takes them.
pub fn count_unknown_snapshots(
    days: &VecDeque<Day>,
    rows: &[u32],
    exit: &Exit,
    prices: Prices,
    gate: Option<&DelistingGate>,
    unknown: &mut [u64],
) -> u64 {
    // (`not_bought`: also the rows the Strategy would not buy on the decision day.)
    let Some(fill) = days.get(1) else {
        return 0;
    };
    let value = |day: &Day, k: usize, i: u32| -> f64 {
        let v = &day.values[k];
        if v.len() == 1 { v[0] } else { v[i as usize] }
    };
    let decision = &days[0];
    let first_snapshot = exit.rule.snapshot_start();
    let mut bought = 0;
    for &i in rows {
        let open = value(fill, prices.open, i);
        if !(open > 0.0 && open.is_finite()) || not_bought(exit, gate, decision, i).is_some() {
            continue;
        }
        // Not bought where the open is stuck at the upper price limit (as `follow` takes it).
        if stuck_at_limit(
            true,
            value(decision, prices.close, i),
            [
                open,
                value(fill, prices.high, i),
                value(fill, prices.limit_low, i),
                value(fill, prices.close, i),
            ],
            value(fill, prices.raw_open, i),
        ) {
            continue;
        }
        bought += 1;
        for (k, &root) in exit.columns[first_snapshot..]
            .iter()
            .take(unknown.len())
            .enumerate()
        {
            if !value(decision, root, i).is_finite() {
                unknown[k] += 1;
            }
        }
    }
    bought
}

/// The positions followed; `SPAN` also records their extremes (a separate instance, so that
/// the returns alone cost what they did).
#[inline(always)]
fn follow<const SPAN: bool>(
    days: &VecDeque<Day>,
    rows: &[u32],
    exit: &Exit,
    prices: Prices,
    around: Around<'_>,
    out: &mut [f64],
    span: &mut [(f64, f64)],
) -> Followed {
    let Around { market, gate } = around;
    for &i in rows {
        out[i as usize] = f64::NAN;
    }
    if SPAN {
        for &i in rows {
            span[i as usize] = (f64::NAN, f64::NAN);
        }
    }
    let mut left: Vec<(u32, f64)> = Vec::new();
    for &i in rows {
        if let Some(why) = not_bought(exit, gate, &days[0], i) {
            left.push((i, why));
        }
    }
    let Some(fill) = days.get(1) else {
        return Followed { bought: 0, left };
    };
    let value = |day: &Day, k: usize, i: u32| -> f64 {
        let v = &day.values[k];
        if v.len() == 1 { v[0] } else { v[i as usize] }
    };
    // A delisting notice usable in a decision of the first `to` days of an instrument: what
    // the answer says of the position, never what the Exit decides (docs/spec/qql.md exit_return).
    let touched = |lane: u32, to: usize| {
        gate.is_some_and(|g| {
            g.has(lane as usize)
                && days
                    .iter()
                    .take(to)
                    .any(|d| g.usable(lane as usize, d.date.0))
        })
    };
    // The snapshots at the decision, a per-share one in adjusted terms (restated on D by
    // D's ratio), `snapshots.len()` per position.
    let decision = &days[0];
    let snapshots = exit.rule.snapshots();
    let first_snapshot = exit.rule.snapshot_start();
    // The tracks follow the snapshots in the same cells (NaN until a day's value is known),
    // also in adjusted terms when per share.
    let tracks = exit.rule.tracks();
    let follows_close_high = exit.rule.reads_close_high();
    let mut held: Vec<Held> = Vec::with_capacity(rows.len());
    let mut bought = 0u64;
    let mut taken: Vec<(f64, bool)> =
        Vec::with_capacity(rows.len() * (snapshots.len() + tracks.len()));
    for &i in rows {
        if not_bought(exit, gate, decision, i).is_some() {
            continue;
        }
        let open = value(fill, prices.open, i);
        if !(open > 0.0 && open.is_finite()) {
            continue;
        }
        // A BUY at an open stuck at the upper price limit does not fill, and is not carried
        // (quantity-engine.md §4.2a).
        if stuck_at_limit(
            true,
            value(decision, prices.close, i),
            [
                open,
                value(fill, prices.high, i),
                value(fill, prices.limit_low, i),
                value(fill, prices.close, i),
            ],
            value(fill, prices.raw_open, i),
        ) {
            continue;
        }
        let entry = open * exit.fill;
        let entry_decimal = fill_decimal(value(fill, prices.raw_open, i), exit.slippage_bps);
        // A per-share snapshot is kept in shares of the day, as the engine keeps it: the value
        // of the decision's day, restated by the split of the fill's open if there is one.
        let restate = restate_per_share(value(fill, prices.factor, i));
        taken.extend(snapshots.iter().zip(&exit.columns[first_snapshot..]).map(
            |(snapshot, &root)| {
                let v = value(decision, root, i);
                match (snapshot.per_share, restate) {
                    (true, Some(f)) => (v * f, true),
                    (per_share, _) => (v, per_share),
                }
            },
        ));
        taken.extend(tracks.iter().map(|track| (f64::NAN, track.per_share)));
        let mut position = Held::new(i, entry, exit.lots, entry_decimal);
        position.last_close = value(decision, prices.close, i);
        held.push(position);
    }
    bought += held.len() as u64;
    let per = snapshots.len() + tracks.len();
    let track_starts: Vec<usize> = (0..tracks.len())
        .map(|t| exit.rule.track_start(t))
        .collect();
    let mut stack: Vec<Cell> = Vec::new();
    // Per session: the positions that decide (by index in `held`), their ratios and
    // snapshot cells (`per` each), and the decisions.
    let mut deciding: Vec<(usize, f64)> = Vec::with_capacity(held.len());
    let mut cells: Vec<SnapshotCell> = Vec::with_capacity(held.len() * per);
    let mut decided: Vec<ExitCells> = Vec::with_capacity(held.len());
    let mut sold: Vec<bool> = vec![false; held.len()];
    let mut scratch = Scratch::default();
    let last = exit.horizon.min(days.len() - 1);
    for (s, day) in days.iter().enumerate().take(last + 1).skip(1) {
        if held.is_empty() {
            break;
        }
        let bars = (s - 1) as u64;
        let value = |k: usize, i: u32| -> f64 {
            let v = &day.values[k];
            if v.len() == 1 { v[0] } else { v[i as usize] }
        };
        // The prices are the instruments' (one value each).
        let opens = &day.values[prices.open][..];
        let highs = &day.values[prices.high][..];
        let lows = prices.low.map(|k| &day.values[k][..]);
        let closes = &day.values[prices.close][..];
        let raw_closes = &day.values[prices.raw_close][..];
        let raw_opens = &day.values[prices.raw_open][..];
        let limits_low = &day.values[prices.limit_low][..];
        let factors = &day.values[prices.factor][..];
        let raw_highs = prices.raw_high.map(|k| &day.values[k][..]);
        let raw_lows = prices.raw_low.map(|k| &day.values[k][..]);
        deciding.clear();
        cells.clear();
        sold.clear();
        sold.resize(held.len(), false);
        // A session nobody has a row of, with rows after it: the exchange traded nothing that
        // day (known-limits K37), and carried none of the sales decided before it. They are
        // decided again from the next session's close, as the Preview does.
        let nobody_traded = market.is_some_and(|m| m.nobody_traded(day.date));
        for (q, p) in held.iter_mut().enumerate() {
            if nobody_traded {
                p.pending = None;
            }
            let i = p.i as usize;
            let open = opens[i];
            let close = closes[i];
            // Only the day's own decision may bring a kept-back sale back.
            p.unfilled = None;
            let ratio = raw_closes[i] / close;
            let has_row = close.is_finite() && ratio.is_finite() && ratio > 0.0;
            // A split at this open converts the shares before any sale fills, whether the day
            // has a price row or only the adjustment factor's.
            if let Some(f) = p.session(if has_row { ratio } else { f64::NAN }, factors[i]) {
                for (x, per_share) in &mut taken[q * per..(q + 1) * per] {
                    if *per_share {
                        *x *= f;
                    }
                }
            }
            // Nothing whole left of the shares: the engine closes the position out, without a
            // sale, and cancels its orders.
            if p.closed {
                left.push((p.i, CLOSED_BY_CONVERSION));
                sold[q] = true;
                continue;
            }
            // A SELL at an open stuck at the lower price limit does not fill; the Exit is
            // decided again at this close (quantity-engine.md §4.2a).
            if p.pending.is_some()
                && open > 0.0
                && open.is_finite()
                && stuck_at_limit(
                    false,
                    p.last_close,
                    [open, highs[i], limits_low[i], close],
                    raw_opens[i],
                )
            {
                p.unfilled = p.pending.take();
            }
            if let Some(sale) = p.pending
                && open > 0.0
                && open.is_finite()
            {
                p.pending = None;
                match sale {
                    Sale::All => {
                        out[p.i as usize] =
                            (p.proceeds + p.held * open / p.entry) * exit.keep - 1.0;
                        // The sale of day `s`'s open was decided at `s - 1`: a notice usable
                        // on an earlier day would have sold (or not bought) before it.
                        if touched(p.i, s.saturating_sub(1)) {
                            out[p.i as usize] = f64::NAN;
                            left.push((p.i, DELISTING));
                        }
                        if SPAN {
                            // The highest high and the lowest low until the sale's open.
                            span[p.i as usize] = (p.high / p.entry - 1.0, p.low / p.entry - 1.0);
                        }
                        sold[q] = true;
                        continue;
                    }
                    Sale::Stage1 => {
                        p.sell_first_stage(open, &exit.rule);
                    }
                }
            }
            if !has_row {
                // No row: the position is carried, without a decision.
                continue;
            }
            // NaN until the first high and low (`max` and `min` keep the number of the two).
            p.high = p.high.max(highs[i]);
            if follows_close_high {
                p.close_high = p.close_high.max(close);
                p.traded_close_high = p.traded_close_high.max(raw_closes[i]);
            }
            if let Some(lows) = lows {
                p.low = p.low.min(lows[i]);
            }
            if let Some(raw) = raw_highs {
                p.traded_high = p.traded_high.max(raw[i]);
            }
            if let Some(raw) = raw_lows {
                p.traded_low = p.traded_low.min(raw[i]);
            }
            let was = std::mem::replace(&mut p.last_close, close);
            let _ = was;
            if p.pending.is_some() {
                continue;
            }
            deciding.push((q, ratio));
            cells.extend(taken[q * per..(q + 1) * per].iter().map(|&(v, per_share)| {
                let _ = per_share;
                if v.is_finite() {
                    SnapshotCell {
                        value: v,
                        unknown: 0,
                    }
                } else {
                    // Any unknown reason: the measure only needs that it is unknown.
                    SnapshotCell {
                        value: f64::NAN,
                        unknown: 1,
                    }
                }
            }));
        }
        if !deciding.is_empty() {
            // Today's values of the tracks, read as the decision reads the position (before
            // the update), raise (lower) the kept ones; the decision then reads them.
            if !tracks.is_empty() {
                update_tracks(
                    &TrackStep {
                        tracks,
                        starts: &track_starts,
                        first: snapshots.len(),
                        per,
                        bars,
                        value: &|k, i| value(k, i),
                        columns: &exit.columns,
                    },
                    &held,
                    &deciding,
                    &mut taken,
                    &mut cells,
                    &mut stack,
                );
            }
            let positions: Vec<PositionContext<'_>> = deciding
                .iter()
                .enumerate()
                .map(|(d, &(q, ratio))| {
                    context_of(&held[q], bars, ratio, &cells[d * per..(d + 1) * per])
                })
                .collect();
            let column = |k: usize, range: std::ops::Range<usize>, out: &mut Vec<Cell>| {
                let root = exit.columns[k];
                out.extend(
                    deciding[range]
                        .iter()
                        .map(|&(q, _)| cell_of(value(root, held[q].i))),
                );
            };
            exit.rule
                .decide_many(&column, &positions, &mut scratch, &mut decided);
            drop(positions);
            for (&(q, _), cells) in deciding.iter().zip(&decided) {
                let p = &mut held[q];
                // A sale a one-price day kept from filling stays when the Exit cannot be
                // decided again (unknown): an unknown Exit decides nothing for an order.
                if let Some(sale) = p.unfilled.take()
                    && cells.exit.is_err()
                {
                    p.pending = Some(sale);
                    continue;
                }
                if cells.exit_true() {
                    p.pending = Some(Sale::All);
                } else if cells.stage1() && exit.rule.first_stage_lots(p.lots()) > 0 {
                    p.pending = Some(Sale::Stage1);
                }
            }
        }
        // The positions still held, with their snapshots, kept in order.
        let mut kept = 0;
        for q in 0..held.len() {
            if sold[q] {
                continue;
            }
            if kept != q {
                held.swap(kept, q);
                for k in 0..per {
                    taken[kept * per + k] = taken[q * per + k];
                }
            }
            kept += 1;
        }
        held.truncate(kept);
        taken.truncate(kept * per);
    }
    // Not sold by the horizon: a notice usable on any of the decision days is the reason.
    for p in &held {
        if touched(p.i, last + 1) {
            left.push((p.i, DELISTING));
        }
    }
    Followed { bought, left }
}

/// What [`update_tracks`] reads: the tracks, their first market column, the index of the
/// first track among a position's `per` cells and the day's `bars` held and column values.
pub(crate) struct TrackStep<'a> {
    pub(crate) tracks: &'a [Track],
    pub(crate) starts: &'a [usize],
    pub(crate) first: usize,
    pub(crate) per: usize,
    pub(crate) bars: u64,
    pub(crate) value: &'a dyn Fn(usize, u32) -> f64,
    pub(crate) columns: &'a [usize],
}

/// Raises (lowers) the kept value of each track of the `deciding` positions by today's, and
/// restates it in their cells. Kept out of line: most exits have no track.
#[inline(never)]
pub(crate) fn update_tracks(
    step: &TrackStep<'_>,
    held: &[Held],
    deciding: &[(usize, f64)],
    taken: &mut [(f64, bool)],
    cells: &mut [SnapshotCell],
    stack: &mut Vec<Cell>,
) {
    let (per, first) = (step.per, step.first);
    let mut updates: Vec<(usize, usize, f64)> = Vec::new();
    for (d, &(q, ratio)) in deciding.iter().enumerate() {
        let position = context_of(&held[q], step.bars, ratio, &cells[d * per..(d + 1) * per]);
        for (t, track) in step.tracks.iter().enumerate() {
            let start = step.starts[t];
            let found = track.step(
                &|m| cell_of((step.value)(step.columns[start + m], held[q].i)),
                &position,
                stack,
            );
            let Some(Ok(v)) = found else {
                continue;
            };
            if !v.is_finite() {
                continue;
            }
            let kept = taken[q * per + first + t].0;
            let v = match (kept.is_finite(), track.max) {
                (false, _) => v,
                (true, true) => kept.max(v),
                (true, false) => kept.min(v),
            };
            updates.push((d, t, v));
        }
    }
    for (d, t, v) in updates {
        let (q, _) = deciding[d];
        let k = first + t;
        taken[q * per + k].0 = v;
        cells[d * per + k] = SnapshotCell {
            value: v,
            unknown: 0,
        };
    }
}

/// What a decision reads of a held position: its prices restated per share of the day (the
/// day's `ratio` of the raw close over the adjusted one) and its snapshots and tracks.
#[inline(always)]
pub(crate) fn context_of<'a>(
    p: &Held,
    bars: u64,
    ratio: f64,
    snapshot: &'a [SnapshotCell],
) -> PositionContext<'a> {
    // The engine's own values where they are followed (the fill price, and the extremes a rule
    // reads), else the adjusted ones restated per share of the day (which nothing reads).
    let entry = p.entry_decimal.map_or(p.entry * ratio, engine_float);
    let (high, low, close_high) = (
        if p.traded_high.is_nan() {
            p.high * ratio
        } else {
            p.traded_high
        },
        if p.traded_low.is_nan() {
            p.low * ratio
        } else {
            p.traded_low
        },
        if p.traded_close_high.is_nan() {
            p.close_high * ratio
        } else {
            p.traded_close_high
        },
    );
    PositionContext {
        bars_held: bars,
        entry_price: entry,
        first_entry_price: entry,
        high_since_entry: high,
        low_since_entry: low,
        close_high_since_entry: close_high,
        lots: p.lots(),
        entered_lots: p.lots(),
        stage: p.stage,
        snapshot,
    }
}

/// Why `exit_return` of `exit` is known or not, per instrument of `rows` (the code, into
/// `out`; the rows not followed stay as they are): `returns` is what [`exit_returns`] gave
/// for the same rows.
///
/// - [`SOLD`] (0): sold by `days[exit.horizon]`, the return is known.
/// - [`NO_FILL_DAY`] (1): not bought, the instrument has no open on the next session.
/// - [`NO_NEXT_DAY`] (2): not bought, the data has no session after the decision day.
/// - [`DATA_ENDED`] (3): bought and not yet sold, but the data ends before the horizon.
/// - [`UNSOLD`] (4): bought and not sold by the horizon, which the data covers.
/// - [`DELISTING`] (6): a delisting notice is usable on a decision day of the position
///   before its sale (or in the days it was followed), so the Strategy would not have bought
///   it or would have sold it then; the answer gives no value (the Exit never reads a notice).
/// - [`SUPERVISED`] (7): not bought, the instrument is supervised (監理銘柄) in the decision of
///   the day, by the notices usable then (quantity-engine.md §4.1).
/// - [`EXIT_AT_DECISION`] (8): not bought, the Exit of the market holds on the decision day (the
///   Strategy buys only where the Exit does not).
/// - [`EXIT_UNKNOWN_AT_DECISION`] (9): not bought, the Exit of the market cannot be computed on
///   the decision day (strategy.md 4.3).
/// - [`CLOSED_BY_CONVERSION`] (10): bought, and a conversion left less than a whole share, so
///   the position was closed out without a sale (quantity-engine.md 4.5).
/// - [`LIMIT_STUCK_FILL`] (5): not bought, the open of the next session is stuck at the upper
///   price limit (quantity-engine.md §4.2a).
pub fn exit_states(
    days: &VecDeque<Day>,
    rows: &[u32],
    exit: &Exit,
    prices: Prices,
    returns: &[f64],
    left: &[f64],
    out: &mut [f64],
) {
    for &i in rows {
        out[i as usize] = if returns[i as usize].is_finite() {
            SOLD
        } else if left[i as usize].is_finite() {
            // Left without a value for a reason [`follow`] knows (the code it gave).
            left[i as usize]
        } else if let Some(fill) = days.get(1) {
            let v = &fill.values[prices.open];
            let open = if v.len() == 1 { v[0] } else { v[i as usize] };
            let at = |day: &Day, k: usize| {
                let v = &day.values[k];
                if v.len() == 1 { v[0] } else { v[i as usize] }
            };
            if !(open > 0.0 && open.is_finite()) {
                NO_FILL_DAY
            } else if stuck_at_limit(
                true,
                at(&days[0], prices.close),
                [
                    open,
                    at(fill, prices.high),
                    at(fill, prices.limit_low),
                    at(fill, prices.close),
                ],
                at(fill, prices.raw_open),
            ) {
                LIMIT_STUCK_FILL
            } else if days.len() - 1 < exit.horizon {
                DATA_ENDED
            } else {
                UNSOLD
            }
        } else {
            NO_NEXT_DAY
        };
    }
}

pub const SOLD: f64 = 0.0;
pub const NO_FILL_DAY: f64 = 1.0;
pub const NO_NEXT_DAY: f64 = 2.0;
pub const DATA_ENDED: f64 = 3.0;
pub const UNSOLD: f64 = 4.0;
pub const LIMIT_STUCK_FILL: f64 = 5.0;
pub const DELISTING: f64 = 6.0;
pub const SUPERVISED: f64 = 7.0;
pub const EXIT_AT_DECISION: f64 = 8.0;
pub const EXIT_UNKNOWN_AT_DECISION: f64 = 9.0;
pub const CLOSED_BY_CONVERSION: f64 = 10.0;

/// The reasons a row is left without a value that [`Followed::left`] gives, by place in the
/// counts of the answer's notes ([`left_index`]).
pub const LEFT_REASONS: usize = 5;
pub const LEFT_CODES: [f64; LEFT_REASONS] = [
    DELISTING,
    SUPERVISED,
    EXIT_AT_DECISION,
    EXIT_UNKNOWN_AT_DECISION,
    CLOSED_BY_CONVERSION,
];

/// The place of the reason `code` among [`LEFT_CODES`].
pub fn left_index(code: f64) -> usize {
    LEFT_CODES
        .iter()
        .position(|&c| c == code)
        .expect("a reason a follow gives")
}

/// `v` as the decimal its shortest text says (`format!("{v}")` read as a decimal), as the
/// engine reads a price. A value of at most four decimals and fifteen digits is that decimal
/// without the text: no other decimal that short is nearest to the same `f64`.
pub(crate) fn decimal_of(v: f64) -> Option<Decimal> {
    let k = (v * 1e4).round();
    if k.abs() < 1e15 && k / 1e4 == v {
        return Some(Decimal::new(k as i64, 4));
    }
    format!("{v}").parse().ok()
}

/// The `f64` nearest to `d` (its text read as an `f64`), as the engine reads a decimal. An
/// integer below 2^53 over a power of ten up to 10^22 are both exact, so their quotient is that
/// nearest value without the text.
pub(crate) fn engine_float(d: Decimal) -> f64 {
    const TENS: [f64; 23] = [
        1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
        1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
    ];
    let mantissa = d.mantissa();
    match TENS.get(d.scale() as usize) {
        Some(ten) if mantissa.unsigned_abs() < 1 << 53 => mantissa as f64 / ten,
        _ => d.to_string().parse().unwrap_or(f64::NAN),
    }
}

/// The price a BUY fills at an unadjusted `open`, as the engine computes it: in decimal,
/// `open × (1 + slippage)`.
pub(crate) fn fill_decimal(open: f64, slippage_bps: f64) -> Option<Decimal> {
    let (open, bps) = (decimal_of(open)?, decimal_of(slippage_bps)?);
    Some(open * (Decimal::ONE + bps / Decimal::from(10_000)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    /// A position's shares are converted one factor row at a time, a day without a price row
    /// included, whole shares each time (200 shares through 1:3 and 3:1 are 66 and then 198),
    /// and the session of the fill converts nothing (旧Issue 1732).
    #[test]
    fn shares_are_converted_by_each_factor_row_as_the_engine_does() {
        let mut held = Held::new(0, 100.0, 2, None);
        // The fill's session: its factor row is the position's own, not a conversion.
        assert_eq!(held.session(1.0, 3.0), None);
        assert_eq!(held.shares, 200);
        // Two days without a price row (NaN ratio), a factor each.
        assert_eq!(held.session(f64::NAN, 3.0), Some(3.0));
        assert_eq!(held.shares, 66);
        assert_eq!(held.session(f64::NAN, 1.0 / 3.0), Some(1.0 / 3.0));
        assert_eq!(held.shares, 198);
        // A NULL or absent factor (NaN) and a factor of 1 convert nothing.
        assert_eq!(held.session(3.0, f64::NAN), None);
        assert_eq!(held.session(3.0, 1.0), None);
        assert_eq!(held.shares, 198);
        // The ratio of the day is kept for the prices.
        assert_eq!(held.ratio, 3.0);
        // The engine's conversion, by the same function.
        assert_eq!(ShareConversion::of(3.0).unwrap().unwrap().shares(200).0, 66);
    }

    /// The engine's own conversions (`qrp-engine` money.rs), by the text of the number.
    fn by_text(value: f64) -> Decimal {
        Decimal::from_str(&format!("{value}")).unwrap()
    }
    fn float_by_text(value: Decimal) -> f64 {
        value.to_string().parse().unwrap_or(f64::NAN)
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    /// Prices of every shape a bar can have: on the grids of 1, 0.1, 0.01 and 0.0001 yen, off
    /// them by one unit in the last place, results of arithmetic, large and tiny.
    fn prices(rng: &mut Rng, n: usize) -> Vec<f64> {
        let mut out = vec![
            0.0,
            1.0,
            0.1,
            0.3,
            1e-4,
            9.9999e-5,
            1e11,
            1e11 + 0.5,
            99_999_999_999.999_9,
        ];
        while out.len() < n {
            let whole = rng.below(2_000_000) as f64;
            let v = match rng.below(8) {
                0 => whole,
                1 => whole / 10.0,
                2 => whole / 100.0,
                3 => whole / 1e4,
                4 => f64::from_bits((whole / 10.0).to_bits() + rng.below(3)),
                5 => (whole / 10.0) * 1.1 / 1.1,
                6 => whole * 1e-7 + rng.below(1000) as f64,
                _ => {
                    f64::from_bits(rng.next() >> 2 | 0x3FF0_0000_0000_0000 & 0x4FFF_FFFF_FFFF_FFFF)
                }
            };
            if v.is_finite() && v >= 0.0 {
                out.push(v);
            }
        }
        out
    }

    #[test]
    fn the_decimal_of_a_price_is_the_one_of_its_text() {
        let mut rng = Rng(0x2545_F491_4F6C_DD1D);
        for v in prices(&mut rng, 400_000) {
            assert_eq!(decimal_of(v), Some(by_text(v)), "{v:?}");
        }
    }

    #[test]
    fn the_float_of_a_decimal_is_the_one_of_its_text() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        // Mantissas around 2^53 and the powers of ten the quick path stops at, scales 0..=28.
        for _ in 0..400_000 {
            let mantissa = match rng.below(4) {
                0 => rng.below(1 << 53) as i64,
                1 => (1i64 << 53) - 3 + rng.below(6) as i64,
                2 => rng.below(u64::MAX >> 2) as i64,
                _ => rng.below(100_000_000) as i64,
            };
            let scale = rng.below(29) as u32;
            let d = Decimal::new(mantissa, scale);
            let (fast, text) = (engine_float(d), float_by_text(d));
            assert_eq!(fast.to_bits(), text.to_bits(), "{d}");
        }
    }

    #[test]
    fn the_fill_price_is_the_engines_through_the_text() {
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        let slippages = [0.0, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 12.5, 100.0, 0.01];
        for v in prices(&mut rng, 100_000) {
            for bps in slippages {
                let by_the_text =
                    by_text(v) * (Decimal::ONE + by_text(bps) / Decimal::from(10_000));
                let fast = fill_decimal(v, bps).unwrap();
                assert_eq!(fast, by_the_text, "{v:?} {bps}");
                assert_eq!(
                    engine_float(fast).to_bits(),
                    float_by_text(by_the_text).to_bits(),
                    "{v:?} {bps}"
                );
            }
        }
    }
}
