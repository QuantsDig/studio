//! The branches of an exit that `exit_return` can never take (qql.md `exit_return`, known-limits
//! R57): a condition on the held position that no position `exit_return` follows can meet.
//!
//! `exit_return` follows one position per decision row, bought once: it sells the first stage
//! (exit1, half the lots) and then the rest, and it judges a position on the sessions up to the
//! horizon. So `position.stage` is 0 or 1 (always 0 without an exit1), exit1 is judged at the
//! stage 0 only, `position.bars_held` stops two sessions before the horizon, the lots stay what
//! the query gives them (until a split or a consolidation), and the position is never added to
//! (its average and first fill prices are the same).
//!
//! A condition is found by its form: a comparison of one such field with a constant (or of the
//! two fill prices), and their `&`, `|` and `!`. It is judged in three-valued logic, over every
//! position the field allows (`true | unknown` is true, `false & unknown` is false), and is
//! dead when it is false for all of them. Not seen: the field in an arithmetic expression, or
//! compared with what is not a constant.

use qrp_dsl::{Ast, BinaryOp, NodeKind, POSITION, Program, UnaryOp};

/// What makes a branch dead.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeadKind {
    /// The stage alone (0 or 1): the query cannot meet it whatever the data. The query is refused.
    Stage,
    /// `position.bars_held` beyond the last session an exit is judged on.
    BarsHeld,
    /// `position.lots`, which only a split or a consolidation changes.
    Lots,
    /// `position.entry_price` against `position.first_entry_price`: never added to.
    EntryPrices,
}

/// The text a dead branch is in.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DeadRole {
    Exit1,
    /// The Exit that reads the position (`exit_held`, or the Exit of a Strategy).
    ExitHeld,
    /// The expression or the condition of the track of this name.
    Track(String),
}

/// A branch of an exit that is never taken.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DeadBranch {
    pub role: DeadRole,
    pub kind: DeadKind,
    /// The condition, written in the form it was found (`position.stage >= 2`).
    pub text: String,
}

/// The facts of one exit that decide what its position can be.
#[derive(Clone, Copy, Debug)]
pub struct Reach {
    pub has_exit1: bool,
    /// The last session a sale may fill on, counted from the decision day.
    pub horizon: usize,
    /// The lots the position holds.
    pub lots: u64,
}

impl Reach {
    /// Whether exit1 sells anything: half of the lots, rounded down, is one lot or more.
    pub fn exit1_sells(&self) -> bool {
        self.has_exit1 && self.lots / 2 >= 1
    }

    /// The last `position.bars_held` a decision is made on: the sale fills on the next open,
    /// which has to be the horizon's or before.
    pub fn last_bars_held(&self) -> i64 {
        self.horizon.saturating_sub(2) as i64
    }
}

/// A position as the three-valued logic reads it: `None` is any.
#[derive(Clone, Copy)]
struct Env {
    stage: Option<i64>,
    bars_held: Option<i64>,
    lots: Option<i64>,
    /// The average and the first fill price are the same.
    one_fill: bool,
}

const ANY: Env = Env {
    stage: None,
    bars_held: None,
    lots: None,
    one_fill: false,
};

/// The dead branches of a program that reads the position, as the role says. A branch is
/// the smallest condition found: the comparison (`position.stage >= 2`), or the `&`/`|` of
/// comparisons none of which is dead by itself.
pub(crate) fn dead_branches(
    program: &Program,
    role: &DeadRole,
    reach: Reach,
    out: &mut Vec<DeadBranch>,
) {
    let ast = &program.source().ast;
    let found = Found {
        program,
        ast,
        role,
        reach,
    };
    found.walk(ast.root, out);
}

struct Found<'a> {
    program: &'a Program,
    ast: &'a Ast,
    role: &'a DeadRole,
    reach: Reach,
}

impl Found<'_> {
    /// The stages a position of this role is judged at.
    fn stages(&self) -> Vec<i64> {
        if matches!(self.role, DeadRole::Exit1) || !self.reach.has_exit1 {
            vec![0]
        } else {
            vec![0, 1]
        }
    }

    /// The positions of each kind of reach, to judge a condition over.
    fn envs(&self, kind: DeadKind) -> Vec<Env> {
        match kind {
            DeadKind::Stage => self
                .stages()
                .into_iter()
                .map(|s| Env {
                    stage: Some(s),
                    ..ANY
                })
                .collect(),
            DeadKind::BarsHeld => (0..=self.reach.last_bars_held())
                .map(|b| Env {
                    bars_held: Some(b),
                    ..ANY
                })
                .collect(),
            DeadKind::Lots => {
                let lots = self.reach.lots as i64;
                let mut envs = vec![Env {
                    stage: Some(0),
                    lots: Some(lots),
                    ..ANY
                }];
                if !matches!(self.role, DeadRole::Exit1) && self.reach.exit1_sells() {
                    envs.push(Env {
                        stage: Some(1),
                        lots: Some(lots - lots / 2),
                        ..ANY
                    });
                }
                envs
            }
            DeadKind::EntryPrices => vec![Env {
                one_fill: true,
                ..ANY
            }],
        }
    }

    /// What makes the condition at `id` dead, if it is.
    fn kind(&self, id: usize) -> Option<DeadKind> {
        [
            DeadKind::Stage,
            DeadKind::BarsHeld,
            DeadKind::Lots,
            DeadKind::EntryPrices,
        ]
        .into_iter()
        .find(|&kind| {
            let envs = self.envs(kind);
            // Exit1 that sells nothing is judged nowhere: said once for the whole exit.
            !envs.is_empty()
                && !(kind == DeadKind::Lots
                    && matches!(self.role, DeadRole::Exit1)
                    && !self.reach.exit1_sells())
                && envs.iter().all(|env| self.truth(id, env) == Some(false))
        })
    }

    fn walk(&self, id: usize, out: &mut Vec<DeadBranch>) {
        match &self.ast.nodes[id].kind {
            NodeKind::Unary(UnaryOp::Not, _) => self.record(id, out),
            NodeKind::Binary(op, a, b) if op.is_comparison() => {
                if self.kind(id).is_some() {
                    self.record(id, out);
                } else {
                    // A comparison of a value computed from conditions (`if(…) > 0`).
                    self.walk(*a, out);
                    self.walk(*b, out);
                }
            }
            NodeKind::Binary(BinaryOp::And, a, b) => {
                if self.kind(id).is_none() {
                    self.walk(*a, out);
                    self.walk(*b, out);
                } else if self.kind(*a).is_some() || self.kind(*b).is_some() {
                    // The branch is dead for one side's sake: that side is the finding.
                    for side in [*a, *b] {
                        if self.kind(side).is_some() {
                            self.walk(side, out);
                        }
                    }
                } else {
                    self.record(id, out);
                }
            }
            NodeKind::Binary(BinaryOp::Or, a, b) => {
                self.walk(*a, out);
                self.walk(*b, out);
            }
            NodeKind::Unary(_, x) => self.walk(*x, out),
            NodeKind::Binary(_, a, b) => {
                self.walk(*a, out);
                self.walk(*b, out);
            }
            NodeKind::Call(_, args) => {
                for x in args.iter().flatten() {
                    self.walk(*x, out);
                }
            }
            _ => {}
        }
    }

    fn record(&self, id: usize, out: &mut Vec<DeadBranch>) {
        let Some(kind) = self.kind(id) else {
            return;
        };
        let branch = DeadBranch {
            role: self.role.clone(),
            kind,
            text: self.describe(id),
        };
        if !out.contains(&branch) {
            out.push(branch);
        }
    }

    /// The condition as it reads, the field first.
    fn describe(&self, id: usize) -> String {
        match &self.ast.nodes[id].kind {
            NodeKind::Binary(op, left, right) if op.is_comparison() => {
                let field = |id: usize| self.field(id);
                match (field(*left), field(*right)) {
                    (Some(l), Some(r)) => format!("position.{l} {} position.{r}", op.symbol()),
                    (Some(l), None) => {
                        format!("position.{l} {} {}", op.symbol(), self.constant(*right))
                    }
                    (None, Some(r)) => format!(
                        "position.{r} {} {}",
                        flipped(*op).symbol(),
                        self.constant(*left)
                    ),
                    (None, None) => "position の条件".to_owned(),
                }
            }
            NodeKind::Unary(UnaryOp::Not, x) => format!("!({})", self.describe(*x)),
            NodeKind::Binary(op @ (BinaryOp::And | BinaryOp::Or), a, b) => {
                format!(
                    "({} {} {})",
                    self.describe(*a),
                    op.symbol(),
                    self.describe(*b)
                )
            }
            _ => "position の条件".to_owned(),
        }
    }

    fn constant(&self, id: usize) -> String {
        match self.program.constant(id) {
            Some(k) if k.fract() == 0.0 && k.abs() < 1e15 => format!("{}", k as i64),
            Some(k) => format!("{k}"),
            None => "?".to_owned(),
        }
    }

    /// The name of the `position` field read at `id` (`stage`, `snap.mid`).
    fn field(&self, id: usize) -> Option<&str> {
        match &self.ast.nodes[id].kind {
            NodeKind::Field {
                alias,
                field: Some(field),
            } if alias == POSITION => Some(field.as_str()),
            _ => None,
        }
    }

    /// Whether the condition at `id` holds for `env`: `None` when it is not known (a field
    /// `env` leaves open, or not a condition this reads).
    fn truth(&self, id: usize, env: &Env) -> Option<bool> {
        match &self.ast.nodes[id].kind {
            NodeKind::Binary(op, left, right) if op.is_comparison() => {
                if let (Some(l), Some(r)) = (self.field(*left), self.field(*right)) {
                    let same = matches!(
                        (l, r),
                        ("entry_price", "first_entry_price") | ("first_entry_price", "entry_price")
                    );
                    if !(same && env.one_fill) {
                        return None;
                    }
                    return Some(matches!(op, BinaryOp::Le | BinaryOp::Ge | BinaryOp::Eq));
                }
                let (op, field, k) = if let Some(f) = self.field(*left) {
                    (*op, f, self.program.constant(*right)?)
                } else {
                    let f = self.field(*right)?;
                    (flipped(*op), f, self.program.constant(*left)?)
                };
                let value = match field {
                    "stage" => env.stage,
                    "bars_held" => env.bars_held,
                    "lots" => env.lots,
                    _ => None,
                }? as f64;
                Some(match op {
                    BinaryOp::Lt => value < k,
                    BinaryOp::Le => value <= k,
                    BinaryOp::Gt => value > k,
                    BinaryOp::Ge => value >= k,
                    BinaryOp::Eq => value == k,
                    _ => value != k,
                })
            }
            NodeKind::Unary(UnaryOp::Not, x) => self.truth(*x, env).map(|t| !t),
            NodeKind::Binary(BinaryOp::And, a, b) => {
                match (self.truth(*a, env), self.truth(*b, env)) {
                    (Some(false), _) | (_, Some(false)) => Some(false),
                    (Some(true), Some(true)) => Some(true),
                    _ => None,
                }
            }
            NodeKind::Binary(BinaryOp::Or, a, b) => {
                match (self.truth(*a, env), self.truth(*b, env)) {
                    (Some(true), _) | (_, Some(true)) => Some(true),
                    (Some(false), Some(false)) => Some(false),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// The comparison with its sides exchanged (`2 <= x` is `x >= 2`).
fn flipped(op: BinaryOp) -> BinaryOp {
    match op {
        BinaryOp::Lt => BinaryOp::Gt,
        BinaryOp::Le => BinaryOp::Ge,
        BinaryOp::Gt => BinaryOp::Lt,
        BinaryOp::Ge => BinaryOp::Le,
        other => other,
    }
}
