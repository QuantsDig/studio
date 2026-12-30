//! The columns of a cross of two means of a price of the bars, worked out from integers.
//!
//! A rule of a cross of two simple means over the bars of a pair is written
//! `fast > slow & lag(fast, 1) <= lag(slow, 1)` (an entry), `fast < slow` (an exit) and their
//! mirror, where `fast` and `slow` are `rolling_mean(m.close, n)`. Every cell of such a column
//! is told by which of the two means is the greater at the bar and at the bar before, and the
//! evaluator works each mean out and each comparison out bar by bar over columns of floats.
//!
//! Where every price of the bars is a decimal of the grid ([`qrp_data::decimal`]) the evaluator's
//! means are the floats nearest to the means of the decimals, worked out from the counts
//! ([`exact_means`](super::exact_means)), and two means of the same number are the same float.
//! Here the same decision is made from the counts alone: the sums of the two windows (a prefix
//! sum of the counts, one for the bars) cross-multiplied by the other's length,
//! `sum_a * len_b` against `sum_b * len_a`, which is `0` exactly when the means are one number
//! and has the sign of `mean_a - mean_b` otherwise. The floats of the two means differ by
//! at least a unit of their last place when the sums differ, and are the same when they do
//! not, as long as `len_a * len_b * (the greatest count) < 2^50` (checked); so the cells are
//! those the evaluator makes, bit for bit.
//!
//! Only that. A rule of another form, a window that is not one of the integer road (a price
//! off the grid, a sum of zero, a window the evaluator does not work out exactly, bars before
//! the first mean is known) is worked out by the evaluator, and the reason is counted
//! ([`stats`]): this is a faster way to the same cells, never another answer.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use qrp_data::{FxBarsRef, decimal};

use super::bars::{BarColumn, FxField};
use super::{Buf, EXACT_LIMIT, EXACT_WINDOW, Op, Plan};

/// The sums of the whole series are held below this (2^62): the difference of two of them,
/// a window's sum, is then an i64 whatever the signs.
const PREFIX_LIMIT: u64 = 1 << 62;
use crate::syntax::BinaryOp;

/// Whether the columns are worked out here when they can be (on by default; a measurement
/// turns it off to time the evaluator alone).
static ENABLED: AtomicBool = AtomicBool::new(true);

/// Turns the integer road on or off for the whole process. The cells are the same either way.
pub fn use_integer_cross(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// How often the integer road was taken, over how many cells, and why it was not.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct CrossStats {
    /// Evaluations whose columns were worked out here, and the cells (bars × rules) they gave.
    pub taken: u64,
    pub cells: u64,
    /// Not taken: some rule is not a cross of two simple means of one price of the bars.
    pub other_form: u64,
    /// Not taken: a price is not a decimal of the grid (or is not finite).
    pub off_grid: u64,
    /// Not taken: a window's sum is zero or too large for the evaluator's exact means, or the
    /// windows are longer than it works out exactly or shorter than 2.
    pub window: u64,
    /// Not taken: the lengths and the prices are so large that two different means could
    /// round to one float (`len_a * len_b * count >= 2^50`), or the sums of the whole series
    /// pass 2^62 (a price of 1e8 over some 9,000 bars; yen bitcoin over some 60,000).
    pub too_large: u64,
    /// Not taken: the bars given are too few to tell the cells from (fewer than the longest
    /// window, or the cells asked for start inside it but not at the first bar).
    pub short: u64,
}

static TAKEN: AtomicU64 = AtomicU64::new(0);
static CELLS: AtomicU64 = AtomicU64::new(0);
static OTHER_FORM: AtomicU64 = AtomicU64::new(0);
static OFF_GRID: AtomicU64 = AtomicU64::new(0);
static WINDOW: AtomicU64 = AtomicU64::new(0);
static TOO_LARGE: AtomicU64 = AtomicU64::new(0);
static SHORT: AtomicU64 = AtomicU64::new(0);

/// The counts since the process began (or [`reset_stats`]).
pub fn stats() -> CrossStats {
    let get = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
    CrossStats {
        taken: get(&TAKEN),
        cells: get(&CELLS),
        other_form: get(&OTHER_FORM),
        off_grid: get(&OFF_GRID),
        window: get(&WINDOW),
        too_large: get(&TOO_LARGE),
        short: get(&SHORT),
    }
}

/// Sets the counts to zero.
pub fn reset_stats() {
    for counter in [
        &TAKEN,
        &CELLS,
        &OTHER_FORM,
        &OFF_GRID,
        &WINDOW,
        &TOO_LARGE,
        &SHORT,
    ] {
        counter.store(0, Ordering::Relaxed);
    }
}

fn count(counter: &AtomicU64) {
    counter.fetch_add(1, Ordering::Relaxed);
}

/// What a column holds at a bar, from the sign of `mean_a - mean_b` at it (`now`) and at the
/// bar before (`before`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Form {
    /// `a > b & lag(a, 1) <= lag(b, 1)`
    CrossesUp,
    /// `a < b & lag(a, 1) >= lag(b, 1)`
    CrossesDown,
    /// `a > b`
    Above,
    /// `a < b`
    Below,
}

/// A rule that is a cross of the means of lengths `a` and `b` of one price of the bars.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Cross {
    pub(super) form: Form,
    pub(super) a: usize,
    pub(super) b: usize,
    pub(super) price: FxField,
    /// The `start` of the exponential means (a cross of simple means has none: `0`). Two crosses of one
    /// price and spans with another `start` are other crosses: their signs are not shared.
    pub(super) start: i64,
}

/// What the signs of a pair of means are held for: the price, the two lengths, the `start`.
pub(super) type PairKey = (FxField, usize, usize, i64);

impl Cross {
    /// What the signs of this cross's pair of means are held for.
    pub(super) fn key(&self) -> PairKey {
        (self.price, self.a, self.b, self.start)
    }

    /// The cross the node `root` of `plan` is, when it is one.
    fn of(plan: &Plan, root: usize) -> Option<Cross> {
        let node = |id: usize| &plan.nodes[id];
        // `rolling_mean(price, n)` of a price of the bars: (n, the node of the price, price).
        let mean = |id: usize| -> Option<(usize, usize, FxField)> {
            let n = node(id);
            let (Op::Rolling(super::Roll::Mean, len), [x]) = (&n.op, n.args.as_slice()) else {
                return None;
            };
            match node(*x).op {
                Op::FxBar(price @ (FxField::Mid(_) | FxField::Bid(_) | FxField::Ask(_))) => {
                    Some((*len, *x, price))
                }
                _ => None,
            }
        };
        // Two means of one price: their lengths, their nodes, the price.
        let two = |a: usize, b: usize| {
            let ((la, xa, price), (lb, xb, _)) = (mean(a)?, mean(b)?);
            (xa == xb).then_some((la, lb, price))
        };
        let compare = |id: usize| -> Option<(BinaryOp, usize, usize)> {
            let n = node(id);
            match (&n.op, n.args.as_slice()) {
                (Op::Bin(op @ (BinaryOp::Gt | BinaryOp::Lt)), &[a, b]) => Some((*op, a, b)),
                _ => None,
            }
        };
        let root_node = node(root);
        let (Op::Bin(op), &[x, y]) = (&root_node.op, root_node.args.as_slice()) else {
            return None;
        };
        let simple = |op: BinaryOp, a: usize, b: usize| {
            let (la, lb, price) = two(a, b)?;
            let form = if op == BinaryOp::Gt {
                Form::Above
            } else {
                Form::Below
            };
            Some(Cross {
                form,
                a: la,
                b: lb,
                price,
                start: 0,
            })
        };
        match op {
            BinaryOp::Gt | BinaryOp::Lt => simple(*op, x, y),
            BinaryOp::And => {
                let (first, a, b) = compare(x)?;
                let cross = simple(first, a, b)?;
                // `lag(a, 1) <= lag(b, 1)` of the same two means (`>=` for a cross down).
                let n = node(y);
                let (Op::Bin(second), &[la, lb]) = (&n.op, n.args.as_slice()) else {
                    return None;
                };
                let lagged = |id: usize, of: usize| {
                    let n = node(id);
                    matches!((&n.op, n.args.as_slice()), (Op::Lag(1), &[x]) if x == of)
                };
                if !(lagged(la, a) && lagged(lb, b)) {
                    return None;
                }
                let form = match (cross.form, second) {
                    (Form::Above, BinaryOp::Le) => Form::CrossesUp,
                    (Form::Below, BinaryOp::Ge) => Form::CrossesDown,
                    _ => return None,
                };
                Some(Cross { form, ..cross })
            }
            _ => None,
        }
    }

    /// Fewest bars a bar needs before it to have both means at it and at the bar before.
    fn reach(&self) -> usize {
        self.a.max(self.b)
    }
}

/// What the integer road works out of `plan` over `bars` from bar `from` on: the rules, one sign for each pair of
/// means at each bar from `start - 1`, and `start`, the first bar whose cell is told here.
pub(super) struct Signed {
    pub(super) rules: Vec<Cross>,
    pub(super) signs: Vec<(PairKey, Vec<i8>)>,
    pub(super) start: usize,
}

/// [`Signed`], or `None` when the evaluator is to work the columns out.
fn signed<E>(plan: &Plan, bars: FxBarsRef<'_>, from: usize) -> Result<Option<Signed>, E> {
    if !ENABLED.load(Ordering::Relaxed) || plan.roots.is_empty() {
        return Ok(None);
    }
    let Some(rules) = plan
        .roots
        .iter()
        .map(|&root| Cross::of(plan, root))
        .collect::<Option<Vec<_>>>()
    else {
        count(&OTHER_FORM);
        return Ok(None);
    };
    if rules
        .iter()
        .any(|r| !(2..=EXACT_WINDOW).contains(&r.a) || !(2..=EXACT_WINDOW).contains(&r.b))
    {
        count(&WINDOW);
        return Ok(None);
    }
    let n = bars.open_times.len();
    let reach = rules.iter().map(Cross::reach).max().unwrap_or(0);
    // The first bar whose cell is told here: where both means are known at it and before it.
    // A column that begins at the first bar of the series has the evaluator's cells before.
    if n <= reach || (from != 0 && from < reach) {
        count(&SHORT);
        return Ok(None);
    }
    let start = from.max(reach);
    // The prices that are read: of the bars before `start` as many as the longest window and
    // one more reach back.
    let low = start - reach;
    let mut prefixes: Vec<(FxField, Vec<i64>, i64)> = Vec::new();
    for rule in &rules {
        if prefixes.iter().any(|(price, _, _)| *price == rule.price) {
            continue;
        }
        let mut prefix = Vec::with_capacity(n - low + 1);
        prefix.push(0i64);
        let (mut sum, mut greatest) = (0i64, 0i64);
        for t in low..n {
            let value = match rule.price {
                FxField::Mid(v) => bars.middle(usize::from(v), t),
                FxField::Bid(v) => bars.bid[usize::from(v)][t],
                FxField::Ask(v) => bars.ask[usize::from(v)][t],
                _ => unreachable!("a price of the bars"),
            };
            let key = decimal::key(value);
            if key == decimal::OFF {
                count(&OFF_GRID);
                return Ok(None);
            }
            greatest = greatest.max(key.abs());
            // A sum of the whole series is not held to the window's bound: a price of 1e8
            // over 9,224 bars is past an i64. Past 2^62 (every difference of two sums is then
            // in an i64 too) the evaluator answers; nothing wraps.
            match sum.checked_add(key) {
                Some(next) if next.unsigned_abs() <= PREFIX_LIMIT => sum = next,
                _ => {
                    count(&TOO_LARGE);
                    return Ok(None);
                }
            }
            prefix.push(sum);
        }
        prefixes.push((rule.price, prefix, greatest));
    }
    // One sign for a pair of means (of the same price) at each bar from `start - 1`:
    // `-1`, `0` or `1` for `mean_a - mean_b`. A pair is worked out once for the rules that
    // share it.
    let mut signs: Vec<(PairKey, Vec<i8>)> = Vec::new();
    for rule in &rules {
        let key = rule.key();
        if signs.iter().any(|(k, _)| *k == key) {
            continue;
        }
        let (_, prefix, greatest) = prefixes
            .iter()
            .find(|(price, _, _)| *price == rule.price)
            .expect("a price's sums");
        let bound = (rule.a as u128) * (rule.b as u128) * (*greatest as u128);
        if bound >= 1 << 50 {
            count(&TOO_LARGE);
            return Ok(None);
        }
        let (a, b) = (rule.a as i64, rule.b as i64);
        // The sums of the windows ending at the bars `start - 1..n` (prefix[k] is of the bars before `low + k`): the
        // prefix sums at the window's end, and `rule.a` and `rule.b` places before, as three slices of one length
        // that are read side by side.
        let (count_of_signs, end) = (n - start + 1, start - low);
        let (newest, of_a, of_b) = (
            &prefix[end..end + count_of_signs],
            &prefix[end - rule.a..end - rule.a + count_of_signs],
            &prefix[end - rule.b..end - rule.b + count_of_signs],
        );
        // A window the evaluator does not work out exactly (a sum of zero, or too large) ends it, told after the
        // loop (the figures of such a window are not used: they wrap where they would not fit).
        let mut unusable = false;
        let out: Vec<i8> = newest
            .iter()
            .zip(of_a)
            .zip(of_b)
            .map(|((&newest, &of_a), &of_b)| {
                let (sum_a, sum_b) = (newest - of_a, newest - of_b);
                unusable |= sum_a == 0
                    || sum_b == 0
                    || sum_a.unsigned_abs() >= EXACT_LIMIT
                    || sum_b.unsigned_abs() >= EXACT_LIMIT;
                let d = sum_a.wrapping_mul(b).wrapping_sub(sum_b.wrapping_mul(a));
                i8::from(d > 0) - i8::from(d < 0)
            })
            .collect();
        if unusable {
            count(&WINDOW);
            return Ok(None);
        }
        signs.push((key, out));
    }
    Ok(Some(Signed {
        rules,
        signs,
        start,
    }))
}

/// The columns of the rules of `plan` over `bars` from bar `from` on (a cell for each bar), or
/// `None` when the evaluator is to work them out. When the columns begin at the first bar of
/// the series, `begin(n)` gives the evaluator's columns over the first `n` bars, whose cells
/// are the first cells (the means are not known there).
pub(super) fn columns<E>(
    plan: &Plan,
    bars: FxBarsRef<'_>,
    from: usize,
    begin: &mut dyn FnMut(usize) -> Result<Vec<BarColumn>, E>,
) -> Result<Option<Vec<BarColumn>>, E> {
    let n = bars.open_times.len();
    let Some(signed) = signed(plan, bars, from)? else {
        return Ok(None);
    };
    built(signed, n, from, begin).map(Some)
}

/// The columns of `signed` (the signs of the pairs from bar `start - 1`) over `n` bars from bar `from` on.
pub(super) fn built<E>(
    signed: Signed,
    n: usize,
    from: usize,
    begin: &mut dyn FnMut(usize) -> Result<Vec<BarColumn>, E>,
) -> Result<Vec<BarColumn>, E> {
    let Signed {
        rules,
        signs,
        start,
    } = signed;
    // The evaluator's cells of the first bars (a column from the series' first bar).
    let mut head = if from < start {
        begin(start)?.into_iter()
    } else {
        Vec::new().into_iter()
    };
    let mut columns = Vec::with_capacity(rules.len());
    for rule in &rules {
        let sign = &signs
            .iter()
            .find(|(k, _)| *k == rule.key())
            .expect("a pair's signs")
            .1;
        let (now, before) = (&sign[1..], &sign[..sign.len() - 1]);
        let mut buf = Buf::pooled(n - from);
        buf.v.clear();
        buf.r.clear();
        if from < start {
            let first = head.next().expect("a column of the first bars");
            buf.v.extend_from_slice(&first.values);
            buf.r.extend_from_slice(&first.reasons);
        }
        let cell = |hit: bool| f64::from(u8::from(hit));
        match rule.form {
            Form::Above => buf.v.extend(now.iter().map(|&s| cell(s > 0))),
            Form::Below => buf.v.extend(now.iter().map(|&s| cell(s < 0))),
            Form::CrossesUp => buf
                .v
                .extend(now.iter().zip(before).map(|(&s, &p)| cell(s > 0 && p <= 0))),
            Form::CrossesDown => buf
                .v
                .extend(now.iter().zip(before).map(|(&s, &p)| cell(s < 0 && p >= 0))),
        }
        buf.r.resize(buf.v.len(), None);
        if !super::buffers_kept() {
            buf.v.shrink_to_fit();
            buf.r.shrink_to_fit();
        }
        columns.push(BarColumn {
            values: buf.v,
            reasons: buf.r,
        });
    }
    count(&TAKEN);
    CELLS.fetch_add((columns.len() * (n - from)) as u64, Ordering::Relaxed);
    Ok(columns)
}

/// The form of a cell of a [`PackedColumn`] (what the column holds at a bar, from the signs of
/// `mean_a - mean_b` at it and at the bar before).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CrossForm {
    /// `a > b & lag(a, 1) <= lag(b, 1)`
    CrossesUp,
    /// `a < b & lag(a, 1) >= lag(b, 1)`
    CrossesDown,
    /// `a > b`
    Above,
    /// `a < b`
    Below,
}

impl From<Form> for CrossForm {
    fn from(form: Form) -> CrossForm {
        match form {
            Form::CrossesUp => CrossForm::CrossesUp,
            Form::CrossesDown => CrossForm::CrossesDown,
            Form::Above => CrossForm::Above,
            Form::Below => CrossForm::Below,
        }
    }
}

/// The columns of the rules of a plan as the integer road makes them, left as the signs of the pairs
/// of means (one byte a bar for a pair, where a column of cells is eight a bar and its reasons): what a cell
/// is, [`PackedColumn::at`] tells, as the cell of the column of floats of [`columns`] is, bit for bit.
#[derive(Debug)]
pub struct PackedSet {
    /// The evaluator's cells of the bars before the first the signs tell (each rule's), when the columns
    /// begin at the first bar of the series; empty otherwise.
    heads: Vec<Vec<f64>>,
    forms: Vec<CrossForm>,
    /// The signs each rule reads (an index of `signs`): rules of one pair share them.
    pair: Vec<usize>,
    signs: Vec<Vec<i8>>,
}

impl PackedSet {
    /// The column of the `i`-th rule.
    pub fn column(&self, i: usize) -> PackedColumn<'_> {
        PackedColumn {
            head: &self.heads[i],
            signs: &self.signs[self.pair[i]],
            form: self.forms[i],
        }
    }

    /// How many columns.
    pub fn len(&self) -> usize {
        self.forms.len()
    }

    pub fn is_empty(&self) -> bool {
        self.forms.is_empty()
    }
}

/// One column of a [`PackedSet`].
#[derive(Clone, Copy, Debug)]
pub struct PackedColumn<'a> {
    head: &'a [f64],
    signs: &'a [i8],
    form: CrossForm,
}

impl PackedColumn<'_> {
    /// The cell at the `i`-th bar of the column (counted from the bar `from` it was made from): 1.0, 0.0, or
    /// the evaluator's cell of a bar the means are not known at (NaN).
    #[inline(always)]
    pub fn at(&self, i: usize) -> f64 {
        let h = self.head.len();
        if i < h {
            return self.head[i];
        }
        let j = i - h;
        let (now, before) = (self.signs[j + 1], self.signs[j]);
        let hit = match self.form {
            CrossForm::Above => now > 0,
            CrossForm::Below => now < 0,
            CrossForm::CrossesUp => (now > 0) & (before <= 0),
            CrossForm::CrossesDown => (now < 0) & (before >= 0),
        };
        f64::from_bits(u64::from(hit) * 0x3FF0_0000_0000_0000)
    }

    /// Whether any of the `N` cells from the `i`-th is 1.0 or NaN (what `at` gives, looked at one by one), put
    /// together without stopping at the first. The cells are to be held (`i + N <= len`).
    #[inline(always)]
    pub fn any_one_or_nan<const N: usize>(&self, i: usize) -> bool {
        let h = self.head.len();
        let mut any = false;
        for at in i..(i + N).min(h) {
            let v = self.head[at];
            any |= (v == 1.0) | v.is_nan();
        }
        if i + N > h {
            let j = i.max(h) - h;
            let m = i + N - i.max(h);
            let (now, before) = (&self.signs[j + 1..j + 1 + m], &self.signs[j..j + m]);
            let pairs = now.iter().zip(before);
            any |= match self.form {
                CrossForm::Above => pairs.fold(false, |a, (&n, _)| a | (n > 0)),
                CrossForm::Below => pairs.fold(false, |a, (&n, _)| a | (n < 0)),
                CrossForm::CrossesUp => pairs.fold(false, |a, (&n, &b)| a | ((n > 0) & (b <= 0))),
                CrossForm::CrossesDown => pairs.fold(false, |a, (&n, &b)| a | ((n < 0) & (b >= 0))),
            };
        }
        any
    }

    /// How many cells the column holds.
    pub fn len(&self) -> usize {
        self.head.len() + self.signs.len().saturating_sub(1)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// [`columns`], left as signs ([`PackedSet`]).
pub(super) fn packed<E>(
    plan: &Plan,
    bars: FxBarsRef<'_>,
    from: usize,
    begin: &mut dyn FnMut(usize) -> Result<Vec<BarColumn>, E>,
) -> Result<Option<PackedSet>, E> {
    let Some(Signed {
        rules,
        signs,
        start,
    }) = signed(plan, bars, from)?
    else {
        return Ok(None);
    };
    let mut head = if from < start {
        begin(start)?.into_iter()
    } else {
        Vec::new().into_iter()
    };
    let mut set = PackedSet {
        heads: Vec::with_capacity(rules.len()),
        forms: Vec::with_capacity(rules.len()),
        pair: Vec::with_capacity(rules.len()),
        signs: Vec::with_capacity(signs.len()),
    };
    for rule in &rules {
        let at = signs
            .iter()
            .position(|(k, _)| *k == rule.key())
            .expect("a pair's signs");
        set.pair.push(at);
        set.forms.push(rule.form.into());
        set.heads.push(if from < start {
            head.next().expect("a column of the first bars").values
        } else {
            Vec::new()
        });
    }
    set.signs = signs.into_iter().map(|(_, of_pair)| of_pair).collect();
    count(&TAKEN);
    CELLS.fetch_add(
        (set.len() * (bars.open_times.len() - from)) as u64,
        Ordering::Relaxed,
    );
    Ok(Some(set))
}
