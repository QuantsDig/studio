//! Chains: pointwise and window functions computed together per lane and window, without a
//! column of values and reasons per node.
//!
//! A chain is a node (its top) with the operands that it alone reads, and theirs, and so on:
//! nodes of pointwise functions (`-`, `+`, `linear_score`, comparisons, ...) and of window
//! functions over the last few cells of their input (`rolling_mean` / `rolling_sum`, `lag`,
//! `difference`, `pct_change`) that are not outputs (roots), not members of a sibling group
//! and not read by anything else (a cross-sectional function reads its own operand as a
//! column). The other operands of its nodes (its leaves) are evaluated as columns as before.
//!
//! On one lane and window a chain's values are those of its nodes evaluated one by one, bit
//! for bit, with the same states at the window's end:
//!
//! - From the first day `S` on which every node is known for certain (every leaf is known
//!   from its last reason on, a window function `n` cells later, or from the window's first
//!   day when the carried cells are known), the nodes are computed together over the
//!   window's days `S..` as values only, each with the expression of its own kernel. A cell
//!   that would get a reason of its own there (a non-finite value of a node below the top, a
//!   zero divisor, a logarithm of a non-positive number, ...) makes the lane compute the
//!   window node by node instead.
//! - The days before `S` (the warm-up of the first window, and the days up to a missing
//!   value and the windows that read it) are computed node by node by the nodes' kernels
//!   over those days only: every function here reads no later day than its own.
//! - A window function's state at the window's end is its input's last cells, as its kernel
//!   keeps them.

use super::*;

/// Where one operand of a chain's node comes from.
#[derive(Clone, Copy, Debug)]
enum Source {
    /// The node at this position of [`Chain::nodes`].
    Inner(usize),
    /// The leaf at this position of [`Chain::leaves`].
    Leaf(usize),
}

/// One chain ([`Plan::chains`]).
#[derive(Debug)]
pub(super) struct Chain {
    /// The nodes, each after the operands of it in the chain; the top last.
    nodes: Vec<usize>,
    /// Per node of `nodes`: its operands.
    operands: Vec<Vec<Source>>,
    /// Per node of `nodes`: how many cells before a day its consumer in the chain reads of it
    /// (a window function's reach; 0 for a pointwise consumer and for the top).
    before: Vec<usize>,
    /// The operands outside the chain, in the order node-by-node evaluation reaches them.
    leaves: Vec<usize>,
}

/// Whether a node of `op` can be computed in a chain.
fn fusable(op: &Op) -> bool {
    match op {
        Op::Neg
        | Op::Not
        | Op::Abs
        | Op::Sign
        | Op::Log
        | Op::Sqrt
        | Op::IsFinite
        | Op::IsKnown
        | Op::Clip(..)
        | Op::Between(..)
        | Op::Digital(..)
        | Op::Linear(..)
        | Op::Normal(..)
        | Op::Bin(_)
        | Op::Joint
        | Op::Lag(_)
        | Op::Difference(_)
        | Op::PctChange(_) => true,
        Op::Rolling(Roll::Mean | Roll::Sum, n) => *n >= 1,
        _ => false,
    }
}

/// The cells before a day that a window function of the chain reads of its input (`None` for
/// a pointwise function).
fn reach(op: &Op) -> Option<usize> {
    match *op {
        Op::Rolling(_, n) => Some(n - 1),
        Op::Lag(n) | Op::Difference(n) | Op::PctChange(n) => Some(n),
        _ => None,
    }
}

/// Finds the plan's chains ([`Plan::chains`], [`Plan::inner`], [`Plan::chain`]).
pub(super) fn plan_chains(plan: &mut Plan) {
    let n = plan.nodes.len();
    let mut uses = vec![0usize; n];
    let mut user: Vec<Option<usize>> = vec![None; n];
    for (id, node) in plan.nodes.iter().enumerate() {
        for &a in &node.args {
            uses[a] += 1;
            user[a] = Some(id);
        }
    }
    // An output is a use of its own.
    for &root in &plan.roots {
        uses[root] += 1;
    }
    let candidate = |id: usize| plan.sibling[id].is_none() && fusable(&plan.nodes[id].op);
    let inner: Vec<bool> = (0..n)
        .map(|id| {
            candidate(id)
                && uses[id] == 1
                && user[id]
                    .is_some_and(|u| candidate(u) && plan.nodes[u].lane == plan.nodes[id].lane)
        })
        .collect();
    let mut chains = Vec::new();
    let mut chain_of = vec![None; n];
    for top in 0..n {
        if !candidate(top) || inner[top] || !plan.nodes[top].args.iter().any(|&a| inner[a]) {
            continue;
        }
        let mut chain = Chain {
            nodes: Vec::new(),
            operands: Vec::new(),
            before: Vec::new(),
            leaves: Vec::new(),
        };
        visit(plan, &inner, top, &mut chain);
        chain_of[top] = Some(chains.len());
        chains.push(chain);
    }
    plan.inner = inner;
    plan.chain = chain_of;
    plan.chains = chains;
}

/// Adds node `id` and the chain's nodes below it to `chain`; returns its position.
fn visit(plan: &Plan, inner: &[bool], id: usize, chain: &mut Chain) -> usize {
    let node = &plan.nodes[id];
    let mut operands = Vec::with_capacity(node.args.len());
    for &a in &node.args {
        if inner[a] {
            let p = visit(plan, inner, a, chain);
            chain.before[p] = reach(&node.op).unwrap_or(0);
            operands.push(Source::Inner(p));
        } else {
            let leaf = match chain.leaves.iter().position(|&l| l == a) {
                Some(leaf) => leaf,
                None => {
                    chain.leaves.push(a);
                    chain.leaves.len() - 1
                }
            };
            operands.push(Source::Leaf(leaf));
        }
    }
    chain.nodes.push(id);
    chain.operands.push(operands);
    chain.before.push(0);
    chain.nodes.len() - 1
}

/// A thread's buffers for computing chains, reused from lane to lane.
#[derive(Default)]
struct Scratch {
    /// Per node of the chain: from which day it is known for certain.
    from: Vec<usize>,
    /// Per leaf: its first `S` cells, for the days before `S`.
    cut: Vec<Option<Buf>>,
    /// Per node: its values and reasons of the days before `S`.
    head: Vec<Option<Buf>>,
    /// Per node below the top: its values of the days `S - before..` (index `before + day`).
    columns: Vec<Vec<f64>>,
    /// A leaf's values with carried cells before them, for a window function.
    joined: Vec<f64>,
    /// The reasons of an operand's cells, for the states' observations.
    known: Vec<Option<Reason>>,
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch::default());
}

impl Lane<'_, '_> {
    /// Evaluates chain `c` ([`Plan::chains`]) on this lane: its leaves as columns, then its
    /// nodes together (see the module), or node by node where they cannot be.
    pub(super) fn eval_chain(&mut self, c: usize) -> Result<(), EvalError> {
        let plan = self.ctx.plan;
        let chain = &plan.chains[c];
        for &leaf in &chain.leaves {
            self.eval(leaf)?;
        }
        let top = *chain.nodes.last().expect("a chain has a top");
        let started = self.ctx.node_times.as_ref().map(|_| Instant::now());
        let fused = SCRATCH.with_borrow_mut(|scratch| self.fused(chain, scratch));
        if let (Some(times), Some(started)) = (&self.ctx.node_times, started) {
            let mut times = times.borrow_mut();
            let time = times.last_mut().expect("the chains' time");
            (time.0, time.1) = (time.0 + started.elapsed(), time.1 + 1);
        }
        match fused {
            Some(buf) => {
                self.memo[top] = Some(buf);
                Ok(())
            }
            // Node by node: the chain's nodes are not evaluated yet, its leaves are.
            None => self.eval_plain(top),
        }
    }

    /// The carried history of window function node `id` on this lane.
    fn carried_history(&self, id: usize) -> Option<&History> {
        let slot = self.ctx.plan.slots[id].expect("a window function has a slot");
        match self.ctx.carry.nodes[self.lane][slot].as_ref()? {
            NodeState::Lag(h)
            | NodeState::Difference(h)
            | NodeState::PctChange(h)
            | NodeState::Rolling(h) => Some(h),
            _ => unreachable!("a window function's state"),
        }
    }

    /// The chain's top over the window computed together, and the states of its window
    /// functions written; `None` (nothing written) when a node must be computed alone.
    fn fused(&self, chain: &Chain, scratch: &mut Scratch) -> Option<Buf> {
        let ctx = self.ctx;
        let plan = ctx.plan;
        let days = ctx.days;
        let k = chain.nodes.len();
        let leaf = |l: usize| self.get(chain.leaves[l]);
        // The first day from which every node is known for certain.
        scratch.from.clear();
        for p in 0..k {
            let op = &plan.nodes[chain.nodes[p]].op;
            let from_of = |s: &Source, from: &[usize]| match *s {
                Source::Inner(q) => from[q],
                Source::Leaf(l) if matches!(plan.nodes[chain.leaves[l]].op, Op::Const(_)) => 0,
                Source::Leaf(l) => match self.known[chain.leaves[l]] {
                    usize::MAX => known_from(leaf(l)),
                    known => known,
                },
            };
            let from = match reach(op) {
                None => chain.operands[p]
                    .iter()
                    .map(|s| from_of(s, &scratch.from))
                    .max()
                    .unwrap_or(0),
                Some(reach) => {
                    let x = from_of(&chain.operands[p][0], &scratch.from);
                    // Known from the window's first day: the carried observations that are
                    // known, newest first, are read as well when they are the days just
                    // before the window.
                    let carried = if x == 0 {
                        self.carried_history(chain.nodes[p])
                            .filter(|h| {
                                h.start()
                                    .is_some_and(|s| s as usize + h.values.len() == ctx.base)
                            })
                            .map_or(0, |h| {
                                h.reasons.iter().rev().take_while(|r| r.is_none()).count()
                            })
                    } else {
                        0
                    };
                    (x + reach).saturating_sub(carried)
                }
            };
            scratch.from.push(from);
        }
        let s = scratch.from[k - 1];
        if s >= days {
            return None;
        }
        let fused = self.fused_from(chain, scratch, s);
        for buf in scratch.cut.iter_mut().chain(&mut scratch.head) {
            if let Some(buf) = buf.take() {
                buf.recycle();
            }
        }
        fused
    }

    /// [`Lane::fused`] from day `s`, which is before the window's end.
    fn fused_from(&self, chain: &Chain, scratch: &mut Scratch, s: usize) -> Option<Buf> {
        let ctx = self.ctx;
        let plan = ctx.plan;
        let days = ctx.days;
        let k = chain.nodes.len();
        let leaf = |l: usize| self.get(chain.leaves[l]);
        let op_of = |p: usize| &plan.nodes[chain.nodes[p]].op;
        // The days before `s`, node by node over those days.
        scratch.head.resize_with(k, || None);
        scratch.cut.resize_with(chain.leaves.len(), || None);
        if s > 0 {
            for (l, cut) in scratch.cut.iter_mut().enumerate().take(chain.leaves.len()) {
                let x = leaf(l);
                let mut buf = Buf::of(0, f64::NAN, None);
                buf.v.extend_from_slice(&x.v[..s]);
                buf.r.extend_from_slice(&x.r[..s]);
                *cut = Some(buf);
            }
            for p in 0..k {
                let operand = |o: usize| -> Option<&Buf> {
                    match *chain.operands[p].get(o)? {
                        Source::Inner(q) => scratch.head[q].as_ref(),
                        Source::Leaf(l) => scratch.cut[l].as_ref(),
                    }
                };
                let (x, y) = (operand(0).expect("an operand"), operand(1));
                let op = op_of(p);
                let out = if op.stateful() {
                    let slot = plan.slots[chain.nodes[p]].expect("a window function has a slot");
                    let carried = ctx.carry.nodes[self.lane][slot].as_ref();
                    // The state at the end of these days is not the window's.
                    let mut discarded = None;
                    stateful(
                        op,
                        x,
                        carried,
                        ctx.base,
                        self.from(chain.nodes[p]),
                        ctx.starts,
                        &mut discarded,
                        &mut ctx.scratch.borrow_mut(),
                    )
                    .finish()
                } else {
                    apply(op, x, y, None, s)
                };
                scratch.head[p] = Some(out);
            }
            // A window function from `s` on reads its input's cells before `s` as known.
            for p in 0..k {
                if let (Some(reach), Source::Inner(q)) = (reach(op_of(p)), chain.operands[p][0]) {
                    let head = scratch.head[q].as_ref().expect("computed");
                    if head.r[s.saturating_sub(reach)..s]
                        .iter()
                        .any(Option::is_some)
                    {
                        return None;
                    }
                }
            }
        }
        // The days from `s` on, together.
        scratch.columns.resize_with(k, Vec::new);
        let mut out = Buf::unset(days);
        let mut ok = true;
        let mut top_finite = true;
        for p in 0..k {
            let id = chain.nodes[p];
            let op = op_of(p);
            let reach = reach(op);
            let mut column = if p + 1 == k {
                std::mem::take(&mut out.v)
            } else {
                let mut column = std::mem::take(&mut scratch.columns[p]);
                column.resize(chain.before[p] + days, 0.0);
                column
            };
            let at = if p + 1 == k { s } else { chain.before[p] + s };
            {
                let target = &mut column[at..at + days - s];
                // The first operand's values from day `from` on (`from` may be before the
                // window: carried cells).
                let from = s as isize - reach.unwrap_or(0) as isize;
                let x: &[f64] = match chain.operands[p][0] {
                    Source::Inner(q) => {
                        let before = chain.before[q];
                        &scratch.columns[q][(before as isize + from) as usize..before + days]
                    }
                    Source::Leaf(l) if from >= 0 => &leaf(l).v[from as usize..],
                    Source::Leaf(l) => {
                        let h = self.carried_history(id).expect("known carried cells");
                        let tail = h.values.len();
                        scratch.joined.clear();
                        scratch
                            .joined
                            .extend_from_slice(&h.values[(tail as isize + from) as usize..]);
                        scratch.joined.extend_from_slice(&leaf(l).v);
                        &scratch.joined
                    }
                };
                let (special, finite) = match reach {
                    Some(_) => steady_window(op, x, target),
                    None => {
                        let y = match chain.operands[p].get(1) {
                            Some(&Source::Inner(q)) => Some(
                                &scratch.columns[q][chain.before[q] + s..chain.before[q] + days],
                            ),
                            Some(&Source::Leaf(l)) => Some(&leaf(l).v[s..]),
                            None => None,
                        };
                        steady_pointwise(op, x, y, target)
                    }
                };
                // A node below the top must be known (finite) on every day; the top's
                // non-finite values are finished below.
                ok &= special && (finite || p + 1 == k);
                top_finite = finite;
            }
            if p + 1 == k {
                out.v = column;
            } else {
                // Its cells before `s` that a window function reads: carried or computed.
                let before = chain.before[p];
                if before > 0 {
                    let start = s as isize - before as isize;
                    for u in start..s as isize {
                        column[(before as isize + u) as usize] = if u < 0 {
                            let consumer = chain.nodes[consumer_of(chain, p)];
                            let h = self.carried_history(consumer).expect("known carried cells");
                            h.values[(h.values.len() as isize + u) as usize]
                        } else {
                            scratch.head[p].as_ref().expect("computed").v[u as usize]
                        };
                    }
                }
                scratch.columns[p] = column;
            }
            if !ok {
                return None;
            }
        }
        // The top: the days before `s` as computed, then the values from `s` finished.
        if s > 0 {
            let head = scratch.head[k - 1].as_ref().expect("computed");
            out.v[..s].copy_from_slice(&head.v);
            out.r[..s].copy_from_slice(&head.r);
        }
        out.r[s..].fill(None);
        if !top_finite {
            finish_values(&mut out.v[s..], &mut out.r[s..]);
        }
        // The window functions' states: their input's newest observations.
        for p in 0..k {
            let op = op_of(p);
            let Some(need) = op.history() else {
                continue;
            };
            let id = chain.nodes[p];
            let empty = History::default();
            let history = self.carried_history(id).unwrap_or(&empty);
            debug_assert!(
                history.seen as usize <= ctx.base,
                "a history carried to the window's first day"
            );
            let slot = plan.slots[id].expect("a window function has a slot");
            let mut next = ctx.next.borrow_mut();
            let into = next.node(slot, self.lane);
            let mut h = match into.take() {
                Some(
                    NodeState::Lag(h)
                    | NodeState::Difference(h)
                    | NodeState::PctChange(h)
                    | NodeState::Rolling(h)
                    | NodeState::Rci(h),
                ) => h,
                _ => History::default(),
            };
            match chain.operands[p][0] {
                Source::Leaf(l) => {
                    let x = leaf(l);
                    advance(history, &x.v, &x.r, ctx.base, need, &mut h);
                }
                Source::Inner(q) => {
                    // Its operand's cells: computed node by node before `s`, known from `s`.
                    scratch.joined.clear();
                    scratch.known.clear();
                    if s > 0 {
                        let head = scratch.head[q].as_ref().expect("computed");
                        scratch.joined.extend_from_slice(&head.v);
                        scratch.known.extend_from_slice(&head.r);
                    }
                    let before = chain.before[q];
                    scratch
                        .joined
                        .extend_from_slice(&scratch.columns[q][before + s..before + days]);
                    scratch.known.resize(days, None);
                    advance(
                        history,
                        &scratch.joined,
                        &scratch.known,
                        ctx.base,
                        need,
                        &mut h,
                    );
                }
            }
            *into = Some(match op {
                Op::Lag(_) => NodeState::Lag(h),
                Op::Difference(_) => NodeState::Difference(h),
                Op::PctChange(_) => NodeState::PctChange(h),
                _ => NodeState::Rolling(h),
            });
        }
        Some(out)
    }
}

/// The position of the node that reads node `p` of `chain`.
fn consumer_of(chain: &Chain, p: usize) -> usize {
    (p + 1..chain.nodes.len())
        .find(|&c| {
            chain.operands[c]
                .iter()
                .any(|s| matches!(s, Source::Inner(q) if *q == p))
        })
        .expect("a node below the top has a consumer")
}

/// A pointwise function's values of known operands `x` (and `y`) into `out` (as long as
/// `out`), each as its kernel computes it ([`apply`]), not finished: whether no cell has a
/// reason of its own (a zero divisor, or outside the function's domain), and whether every
/// value is finite.
fn steady_pointwise(op: &Op, x: &[f64], y: Option<&[f64]>, out: &mut [f64]) -> (bool, bool) {
    let x = &x[..out.len()];
    let finite = match *op {
        Op::Neg => map1(x, out, |v| -v),
        Op::Not => map1(x, out, |v| f64::from(v == 0.0)),
        Op::Abs => map1(x, out, f64::abs),
        Op::Sign => map1(x, out, crate::eval::sign),
        Op::Log => {
            let finite = map1(x, out, f64::ln);
            return (x.iter().fold(true, |a, &v| a & (v > 0.0)), finite);
        }
        Op::Sqrt => {
            let finite = map1(x, out, f64::sqrt);
            return (x.iter().fold(true, |a, &v| a & (v >= 0.0)), finite);
        }
        Op::IsFinite => map1(x, out, |v| f64::from(v.is_finite())),
        Op::IsKnown => {
            out.fill(1.0);
            true
        }
        Op::Clip(lo, hi) => map1(x, out, |v| v.clamp(lo, hi)),
        Op::Between(lo, hi) | Op::Digital(lo, hi) => map1(x, out, |v| between(v, lo, hi)),
        Op::Linear(lo, hi) => map1(x, out, |v| linear(v, lo, hi)),
        Op::Normal(center, width) => map1(x, out, |v| normal(v, center, width)),
        Op::Bin(op) => {
            let y = &y.expect("a second operand")[..out.len()];
            match op {
                BinaryOp::Add => map2(x, y, out, |a, b| a + b),
                BinaryOp::Sub => map2(x, y, out, |a, b| a - b),
                BinaryOp::Max => map2(x, y, out, f64::max),
                BinaryOp::Min => map2(x, y, out, f64::min),
                BinaryOp::Mul => map2(x, y, out, |a, b| a * b),
                BinaryOp::Div => {
                    let finite = map2(x, y, out, |a, b| a / b);
                    return (y.iter().fold(true, |a, &b| a & (b != 0.0)), finite);
                }
                BinaryOp::Lt => map2(x, y, out, |a, b| f64::from(a < b)),
                BinaryOp::Le => map2(x, y, out, |a, b| f64::from(a <= b)),
                BinaryOp::Gt => map2(x, y, out, |a, b| f64::from(a > b)),
                BinaryOp::Ge => map2(x, y, out, |a, b| f64::from(a >= b)),
                BinaryOp::Eq => map2(x, y, out, |a, b| f64::from(a == b)),
                BinaryOp::Ne => map2(x, y, out, |a, b| f64::from(a != b)),
                BinaryOp::And => map2(x, y, out, |a, b| f64::from(a != 0.0 && b != 0.0)),
                BinaryOp::Or => map2(x, y, out, |a, b| f64::from(a != 0.0 || b != 0.0)),
            }
        }
        Op::Joint => map2(x, &y.expect("a second operand")[..out.len()], out, |a, _| a),
        _ => unreachable!("not a pointwise function"),
    };
    (true, finite)
}

/// The exponent bits of an `f64`.
pub(super) const EXPONENT: u64 = 0x7ff0_0000_0000_0000;

/// A value whose top bit is set exactly when `value` is not finite (its exponent bits all
/// set): OR-ed over many values, a test of all of them that compiles to vector code.
#[inline(always)]
pub(super) fn non_finite_bit(value: f64) -> u64 {
    (value.to_bits() & EXPONENT) + (1 << 52)
}

/// Whether the OR of [`non_finite_bit`]s says every value is finite.
#[inline(always)]
pub(super) fn all_finite(bits: u64) -> bool {
    bits >> 63 == 0
}

/// `out[i] = f(x[i])`; whether every value is finite.
#[inline(always)]
fn map1(x: &[f64], out: &mut [f64], f: impl Fn(f64) -> f64) -> bool {
    let mut bits = 0;
    for (o, &v) in out.iter_mut().zip(x) {
        let value = f(v);
        bits |= non_finite_bit(value);
        *o = value;
    }
    all_finite(bits)
}

/// `out[i] = f(x[i], y[i])`; whether every value is finite.
#[inline(always)]
fn map2(x: &[f64], y: &[f64], out: &mut [f64], f: impl Fn(f64, f64) -> f64) -> bool {
    let mut bits = 0;
    for ((o, &a), &b) in out.iter_mut().zip(x).zip(y) {
        let value = f(a, b);
        bits |= non_finite_bit(value);
        *o = value;
    }
    all_finite(bits)
}

/// Sums (or means) of the windows of `N` cells of `x` into `out` (`out[i]` of `x[i..i + N]`),
/// as [`fixed_sums`] computes them; whether every value is finite.
fn sums<const N: usize>(x: &[f64], out: &mut [f64], mean: bool) -> bool {
    let x = &x[..out.len() + N - 1];
    let mut bits = 0;
    if mean {
        for (i, o) in out.iter_mut().enumerate() {
            let w: [f64; N] = std::array::from_fn(|j| x[i + j]);
            let value = w.iter().sum::<f64>() / N as f64;
            bits |= non_finite_bit(value);
            *o = value;
        }
    } else {
        for (i, o) in out.iter_mut().enumerate() {
            let w: [f64; N] = std::array::from_fn(|j| x[i + j]);
            let value = w.iter().sum::<f64>();
            bits |= non_finite_bit(value);
            *o = value;
        }
    }
    all_finite(bits)
}

/// A window function's values into `out` from `x`, its known input from `reach` cells before
/// `out`'s first day, each as its kernel computes it ([`history_kernel`]), not finished:
/// whether no cell has a reason of its own (a zero denominator), and whether every value is
/// finite.
fn steady_window(op: &Op, x: &[f64], out: &mut [f64]) -> (bool, bool) {
    let m = out.len();
    let finite = match *op {
        Op::Rolling(roll, n) => {
            let mean = roll == Roll::Mean;
            let x = &x[..m + n - 1];
            // Some cells at a time, as `Windowed::sums` works the means out.
            let some = if mean && n >= 2 {
                SAME_CELLS.max(8 * n)
            } else {
                m.max(1)
            };
            let mut finite = true;
            for (k, out) in out.chunks_mut(some).enumerate() {
                let x = &x[k * some..k * some + out.len() + n - 1];
                if mean && exact_means(x, n, out, true) {
                    continue;
                }
                finite &= match n {
                    1 => sums::<1>(x, out, mean),
                    2 => sums::<2>(x, out, mean),
                    3 => sums::<3>(x, out, mean),
                    4 => sums::<4>(x, out, mean),
                    5 => sums::<5>(x, out, mean),
                    6 => sums::<6>(x, out, mean),
                    7 => sums::<7>(x, out, mean),
                    8 => sums::<8>(x, out, mean),
                    _ => {
                        // As `Windowed::sums` computes a window of more than 8 cells, each
                        // summed alone: the running totals of a sweep's previews
                        // (`with_running_sums`) are of the columns over bars, which are not
                        // worked out in chains.
                        let mut bits = 0;
                        for (o, w) in out.iter_mut().zip(x.windows(n)) {
                            let sum = w.iter().sum::<f64>();
                            let value = if mean { sum / w.len() as f64 } else { sum };
                            bits |= non_finite_bit(value);
                            *o = value;
                        }
                        all_finite(bits)
                    }
                };
                if mean {
                    exact_means(x, n, out, false);
                    same_means(x, n, out);
                }
            }
            finite
        }
        Op::Lag(_) => {
            out.copy_from_slice(&x[..m]);
            true
        }
        Op::Difference(n) => map2(&x[n..n + m], &x[..m], out, |a, b| a - b),
        Op::PctChange(n) => {
            let finite = map2(&x[n..n + m], &x[..m], out, |a, b| a / b - 1.0);
            return (x[..m].iter().fold(true, |a, &b| a & (b != 0.0)), finite);
        }
        _ => unreachable!("not a window function of a chain"),
    };
    (true, finite)
}
