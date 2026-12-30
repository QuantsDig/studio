//! The columns of a cross of two exponential means of a price of the bars.
//!
//! A rule of a cross of two `ema(price, span, start=..)` of a price of the bars is written like a cross of
//! two simple means (`fast > slow & lag(fast, 1) <= lag(slow, 1)`, `fast < slow` and their mirror,
//! [`super::mean_cross`]). The evaluator works each exponential mean out over a column, and each rule
//! out over columns of floats again, program by program. Here the means are worked out once for each
//! (price, span, start) by the evaluator's own recurrence ([`super::wilder_many`]), so that their
//! floats are the evaluator's, and each pair of them is told by the sign of its difference at each
//! bar; the cells are then made from the signs as those of a cross of means are.
//!
//! Only that. A rule of another form, columns from a bar other than the first, a price that is not
//! a number or a mean that is not (a cell with a reason beyond the first bars) is worked out by the
//! evaluator, and the reason is counted: a faster way to the same cells, never another answer.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use qrp_data::FxBarsRef;

use super::bars::{BarColumn, FxField};
use super::mean_cross::{Cross, Form, PairKey, Signed, built};
use super::{Buf, Op, Plan, WilderState, first_after, known_from, smoothing, wilder_many};
use crate::syntax::BinaryOp;

static ENABLED: AtomicBool = AtomicBool::new(true);

/// Turns the road on or off for the whole process (the cells are the same either way).
pub fn use_ema_cross(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// How often the road was taken, and why not.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct EmaCrossStats {
    pub taken: u64,
    pub other_form: u64,
    pub from_inside: u64,
    pub not_finite: u64,
    pub short: u64,
}

static TAKEN: AtomicU64 = AtomicU64::new(0);
static OTHER_FORM: AtomicU64 = AtomicU64::new(0);
static FROM_INSIDE: AtomicU64 = AtomicU64::new(0);
static NOT_FINITE: AtomicU64 = AtomicU64::new(0);
static SHORT: AtomicU64 = AtomicU64::new(0);

pub fn ema_stats() -> EmaCrossStats {
    let get = |c: &AtomicU64| c.load(Ordering::Relaxed);
    EmaCrossStats {
        taken: get(&TAKEN),
        other_form: get(&OTHER_FORM),
        from_inside: get(&FROM_INSIDE),
        not_finite: get(&NOT_FINITE),
        short: get(&SHORT),
    }
}

pub fn reset_ema_stats() {
    for c in [&TAKEN, &OTHER_FORM, &FROM_INSIDE, &NOT_FINITE, &SHORT] {
        c.store(0, Ordering::Relaxed);
    }
}

fn count(c: &AtomicU64) {
    c.fetch_add(1, Ordering::Relaxed);
}

/// A rule that is a cross of the exponential means of spans `a` and `b` of one price, with the node of
/// each mean and the `start` they share.
fn cross_of(plan: &Plan, root: usize) -> Option<(Cross, (usize, usize), i64)> {
    let node = |id: usize| &plan.nodes[id];
    let mean = |id: usize| -> Option<(usize, usize, FxField, i64)> {
        let n = node(id);
        let (Op::Ema(span, start), [x]) = (&n.op, n.args.as_slice()) else {
            return None;
        };
        match node(*x).op {
            Op::FxBar(price @ (FxField::Mid(_) | FxField::Bid(_) | FxField::Ask(_))) => {
                Some((*span, *x, price, *start))
            }
            _ => None,
        }
    };
    let two = |a: usize, b: usize| {
        let ((sa, xa, price, start_a), (sb, xb, _, start_b)) = (mean(a)?, mean(b)?);
        (xa == xb && start_a == start_b).then_some((sa, sb, price, start_a))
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
        let (sa, sb, price, start) = two(a, b)?;
        let form = if op == BinaryOp::Gt {
            Form::Above
        } else {
            Form::Below
        };
        Some((
            Cross {
                form,
                a: sa,
                b: sb,
                price,
                start,
            },
            (a, b),
            start,
        ))
    };
    match op {
        BinaryOp::Gt | BinaryOp::Lt => simple(*op, x, y),
        BinaryOp::And => {
            let (first, a, b) = compare(x)?;
            let (cross, nodes, start) = simple(first, a, b)?;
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
            Some((Cross { form, ..cross }, nodes, start))
        }
        _ => None,
    }
}

/// The columns of the rules of `plan` over `bars` (from the first bar), or `None` when the evaluator is to
/// work them out. `begin(n)` gives the evaluator's columns over the first `n` bars, whose cells are
/// the first cells (the means are not known there).
pub(super) fn columns<E>(
    plan: &Plan,
    bars: FxBarsRef<'_>,
    from: usize,
    begin: &mut dyn FnMut(usize) -> Result<Vec<BarColumn>, E>,
) -> Result<Option<Vec<BarColumn>>, E> {
    if !ENABLED.load(Ordering::Relaxed) || plan.roots.is_empty() {
        return Ok(None);
    }
    let Some(found) = plan
        .roots
        .iter()
        .map(|&root| cross_of(plan, root))
        .collect::<Option<Vec<_>>>()
    else {
        count(&OTHER_FORM);
        return Ok(None);
    };
    if from != 0 {
        count(&FROM_INSIDE);
        return Ok(None);
    }
    let n = bars.open_times.len();
    // One column of each price (every bar's, none missing), the first bar each mean counts from.
    let mut means: Vec<((FxField, i64), Vec<usize>)> = Vec::new();
    for (cross, _, start) in &found {
        let key = (cross.price, *start);
        let entry = match means.iter().position(|(k, _)| *k == key) {
            Some(at) => at,
            None => {
                means.push((key, Vec::new()));
                means.len() - 1
            }
        };
        for span in [cross.a, cross.b] {
            if !means[entry].1.contains(&span) {
                means[entry].1.push(span);
            }
        }
    }
    let mut series: Vec<((FxField, i64, usize), Buf, usize)> = Vec::new();
    for ((price, start), spans) in &means {
        let mut x = Buf::filled(n, 0.0);
        match *price {
            FxField::Mid(v) => (0..n).for_each(|t| x.v[t] = bars.middle(usize::from(v), t)),
            FxField::Bid(v) => x.v.copy_from_slice(&bars.bid[usize::from(v)][..n]),
            FxField::Ask(v) => x.v.copy_from_slice(&bars.ask[usize::from(v)][..n]),
            _ => unreachable!("a price of the bars"),
        }
        if x.v.iter().any(|v| !v.is_finite()) {
            count(&NOT_FINITE);
            return Ok(None);
        }
        let at = match first_after(*start) {
            Some(after) => after.min(n),
            None => bars.open_times.partition_point(|t| *t < *start),
        };
        let smooths: Vec<(usize, f64)> = spans
            .iter()
            .map(|&span| smoothing(&Op::Ema(span, *start)))
            .collect();
        let mut states = vec![WilderState::default(); spans.len()];
        let (outs, _) = wilder_many(&x, &smooths, at, 0, &mut states);
        for (&span, out) in spans.iter().zip(outs) {
            let known = known_from(&out);
            series.push(((*price, *start, span), out, known));
        }
    }
    let find = |price: FxField, start: i64, span: usize| {
        series
            .iter()
            .find(|(k, _, _)| *k == (price, start, span))
            .expect("a mean worked out")
    };
    // The first bar whose cell is told here: both means known at it and at the bar before.
    let mut first = 1;
    for (cross, _, start) in &found {
        for span in [cross.a, cross.b] {
            first = first.max(find(cross.price, *start, span).2 + 1);
        }
    }
    if n <= first {
        count(&SHORT);
        return Ok(None);
    }
    if series
        .iter()
        .any(|(_, out, known)| out.v[*known..].iter().any(|v| !v.is_finite()))
    {
        count(&NOT_FINITE);
        return Ok(None);
    }
    let mut signs: Vec<(PairKey, Vec<i8>)> = Vec::new();
    let mut rules = Vec::with_capacity(found.len());
    for (cross, _, start) in &found {
        rules.push(*cross);
        let key = cross.key();
        if signs.iter().any(|(k, _)| *k == key) {
            continue;
        }
        let a = &find(cross.price, *start, cross.a).1.v[first - 1..];
        let b = &find(cross.price, *start, cross.b).1.v[first - 1..];
        let out: Vec<i8> = a
            .iter()
            .zip(b)
            .map(|(a, b)| i8::from(a > b) - i8::from(a < b))
            .collect();
        signs.push((key, out));
    }
    let columns = built(
        Signed {
            rules,
            signs,
            start: first,
        },
        n,
        0,
        begin,
    )?;
    count(&TAKEN);
    Ok(Some(columns))
}
