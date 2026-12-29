//! The part of a Strategy's Exit and exit1 that reads the held position (strategy.md §4.5):
//! a role whose expression reads `position.*` is split into the market subexpressions below
//! the position's fields, evaluated over the whole period like any role (each a column of
//! the area), and the pointwise operations above them, computed in the day loop for a held
//! instrument from those columns' cells and the engine's position at D.

use qrp_dsl::{
    Cell, Diagnostic, Function, NodeId, NodeKind, POSITION, ParamValue, Pointwise, PositionField,
    PositionTypes, Program, Reason, Scope, Span,
};
use qrp_engine::PositionContext;

/// One node of a [`Layer`] by how its cell is found.
#[derive(Clone, Debug)]
enum Piece {
    /// Market subexpression `k` of the layer (a column of the area).
    Market(usize),
    Constant(f64),
    Field(PositionField),
    /// A pointwise operation of its operands (the second for a binary operator).
    Operation(NodeId, Option<NodeId>, Pointwise),
    /// `if(condition, then, else)` of its three operands.
    Select(NodeId, NodeId, NodeId, Pointwise),
}

/// The positions [`Layer::values`] takes at once: a block's working cells (16 bytes each, a
/// few vectors of them alive at a time) stay well inside a first-level data cache.
const VALUES_BLOCK: usize = 512;

/// What writes one market column's cell of each position of a range into a cleared vector
/// (the column's number, the positions' range, the vector).
pub type ColumnOf<'a> = dyn Fn(usize, std::ops::Range<usize>, &mut Vec<Cell>) + 'a;

/// The working space of [`Layer::values`].
#[derive(Default, Debug)]
pub(crate) struct Buffers {
    stack: Vec<Vec<Cell>>,
    free: Vec<Vec<Cell>>,
}

/// One step of a [`Layer`]'s expression in post-order: a cell pushed, or an operation of
/// the cells on top of the stack.
#[derive(Clone, Debug)]
enum Step {
    Market(usize),
    Constant(f64),
    Field(PositionField),
    Unary(Pointwise),
    Binary(Pointwise),
    /// `if`: the condition, then the two branches, were pushed.
    Select(Pointwise),
}

/// A role that reads the held position, split for the day loop.
#[derive(Clone, Debug)]
pub(crate) struct Layer {
    program: Program,
    /// By node of the role's expression; `None` below a market subexpression.
    pieces: Vec<Option<Piece>>,
    /// The expression's pieces in post-order (for [`Layer::value`]).
    steps: Vec<Step>,
    /// The market subexpressions, each compiled alone over the shared declarations.
    pub(crate) markets: Vec<Program>,
    /// The operands of the expression's top-level `|`s (empty when it is not an `|`), and
    /// their text, so that a decision row shows which condition held.
    terms: Vec<(NodeId, String)>,
}

/// The cells of one evaluation of a [`Layer`]: the role's value and those of its terms.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LayerCells {
    pub value: Cell,
    pub terms: Vec<Cell>,
}

impl Layer {
    /// Splits `program` (compiled from `source`: the shared declarations `declarations`, a
    /// line break and the role's expression, under `types`) at its market subexpressions.
    /// Diagnostics have spans of `source`.
    pub(crate) fn build(
        program: Program,
        source: &str,
        declarations: &str,
        parameters: &[(&str, ParamValue)],
        types: &PositionTypes,
    ) -> Result<Layer, Vec<Diagnostic>> {
        let chars: Vec<char> = source.chars().collect();
        let text = |span: Span| -> String { chars[span.start..span.end].iter().collect() };
        let nodes = &program.source().ast.nodes;
        let mut pieces: Vec<Option<Piece>> = vec![None; nodes.len()];
        let mut markets = Vec::new();
        let mut diagnostics = Vec::new();
        // The `|` nodes of the top-level chain (the nodes whose operands are `terms`): a term's
        // cell is found by the chain being evaluated, so these nodes are never folded into one
        // market subexpression, even where no `position` is read below them (two or more
        // neighbouring terms of the market at the head of the chain, as in `exit | exit_held`).
        let chain = or_chain(nodes, program.source().ast.root);
        // Parents after children: from the root down, every positional node's operands.
        let mut stack = vec![program.source().ast.root];
        while let Some(id) = stack.pop() {
            let node = &nodes[id];
            let piece = if !program.is_positional(id) && !chain.contains(&id) {
                if let Some(value) = program.constant(id) {
                    Piece::Constant(value)
                } else {
                    if program.node_type(id).scope != Some(Scope::Instrument) {
                        diagnostics.push(Diagnostic::new(
                            "STRATEGY_POSITION_SCOPE",
                            format!(
                                "`position` と組み合わせる値は銘柄ごとの系列にしてください（{}）",
                                program.node_type(id)
                            ),
                            node.span,
                        ));
                        continue;
                    }
                    let market = format!("{declarations}\n{}", text(node.span));
                    match Program::compile_shared(&market, qrp_dsl::Mode::Strategy, parameters) {
                        Ok(compiled) => markets.push(compiled),
                        // A subexpression of a checked expression checks alone; a failure
                        // would be a checker's fault, reported at the subexpression.
                        Err(found) => {
                            diagnostics.extend(found.into_iter().map(|mut d| {
                                d.span = node.span;
                                d
                            }));
                            continue;
                        }
                    }
                    Piece::Market(markets.len() - 1)
                }
            } else {
                match &node.kind {
                    NodeKind::Field { alias, field } if alias == POSITION => {
                        let field = field.as_deref().unwrap_or_default();
                        // A track is kept beside the snapshots, after them.
                        let field = match PositionField::parse(field, types).expect("checked field")
                        {
                            PositionField::Track(k) => {
                                PositionField::Snapshot(types.snapshots.len() + k)
                            }
                            other => other,
                        };
                        Piece::Field(field)
                    }
                    NodeKind::Unary(_, x) => {
                        stack.push(*x);
                        Piece::Operation(*x, None, Pointwise::of(&program, id))
                    }
                    NodeKind::Binary(_, a, b) => {
                        stack.push(*a);
                        stack.push(*b);
                        Piece::Operation(*a, Some(*b), Pointwise::of(&program, id))
                    }
                    NodeKind::Call(Function::If, args) => {
                        let [c, a, b] = [0, 1, 2].map(|k| args[k].expect("an operand of `if`"));
                        stack.extend([c, a, b]);
                        Piece::Select(c, a, b, Pointwise::of(&program, id))
                    }
                    NodeKind::Call(function, args) if function.binary_op().is_some() => {
                        let (a, b) = (args[0].expect("a"), args[1].expect("b"));
                        stack.push(a);
                        stack.push(b);
                        Piece::Operation(a, Some(b), Pointwise::of(&program, id))
                    }
                    NodeKind::Call(_, args) => {
                        // A pointwise function's only series operand is `x`; its bounds are
                        // constants of the call.
                        let x = args[0].expect("x");
                        stack.push(x);
                        Piece::Operation(x, None, Pointwise::of(&program, id))
                    }
                    other => unreachable!("a positional node: {other:?}"),
                }
            };
            pieces[id] = Some(piece);
        }
        if !diagnostics.is_empty() {
            return Err(diagnostics);
        }
        let mut terms = Vec::new();
        let root = program.source().ast.root;
        if chain.contains(&root) {
            let mut open = vec![root];
            while let Some(id) = open.pop() {
                match nodes[id].kind {
                    NodeKind::Binary(qrp_dsl::BinaryOp::Or, a, b) => {
                        open.push(b);
                        open.push(a);
                    }
                    _ => terms.push((id, text(nodes[id].span).trim().to_owned())),
                }
            }
        }
        let steps = post_order(root, &pieces);
        Ok(Layer {
            program,
            pieces,
            steps,
            markets,
            terms,
        })
    }

    /// The checked expression.
    pub(crate) fn program(&self) -> &Program {
        &self.program
    }

    /// The texts of the expression's top-level `|` operands.
    pub(crate) fn term_texts(&self) -> Vec<String> {
        self.terms.iter().map(|(_, text)| text.clone()).collect()
    }

    /// The texts of [`Layer::term_texts`], borrowed.
    pub(crate) fn term_texts_ref(&self) -> impl Iterator<Item = &str> {
        self.terms.iter().map(|(_, text)| text.as_str())
    }

    /// The role's cell and its terms' for a held position: `market(k)` is the cell of market
    /// subexpression `k` for the instrument on the day, and `snapshot(code)` the reason of a
    /// snapshot's unknown code.
    pub(crate) fn eval(
        &self,
        market: &dyn Fn(usize) -> Cell,
        position: &PositionContext<'_>,
        snapshot: &dyn Fn(u8) -> Reason,
    ) -> LayerCells {
        #[cfg(feature = "test-hooks")]
        crate::probe::see(position);
        let mut cells: Vec<Option<Cell>> = vec![None; self.pieces.len()];
        let root = self.program.source().ast.root;
        let value = self.cell(root, market, position, snapshot, &mut cells);
        let terms = self
            .terms
            .iter()
            .map(|(id, _)| cells[*id].expect("evaluated with the root"))
            .collect();
        LayerCells { value, terms }
    }

    /// The role's cell alone (as [`Layer::eval`]'s value), with `stack` (any contents) as
    /// the working space: no allocation once it has grown to the expression's depth.
    pub(crate) fn value(
        &self,
        market: &dyn Fn(usize) -> Cell,
        position: &PositionContext<'_>,
        snapshot: &dyn Fn(u8) -> Reason,
        stack: &mut Vec<Cell>,
    ) -> Cell {
        #[cfg(feature = "test-hooks")]
        crate::probe::see(position);
        stack.clear();
        for step in &self.steps {
            let cell = match step {
                Step::Market(k) => market(*k),
                Step::Constant(v) => Ok(*v),
                Step::Field(field) => field_cell(*field, position, snapshot),
                Step::Unary(op) => {
                    let x = stack.pop().expect("an operand");
                    op.cell(x, None)
                }
                Step::Binary(op) => {
                    let y = stack.pop().expect("a second operand");
                    let x = stack.pop().expect("an operand");
                    op.cell(x, Some(y))
                }
                Step::Select(op) => {
                    let otherwise = stack.pop().expect("an else branch");
                    let then = stack.pop().expect("a then branch");
                    let condition = stack.pop().expect("a condition");
                    op.cell3(condition, then, otherwise)
                }
            };
            stack.push(cell);
        }
        stack.pop().expect("the root's cell")
    }

    /// [`Layer::value`] of `n` held positions at once (`positions[p]`): `market(k, range, out)`
    /// writes market subexpression `k`'s cell of each position of `range` into `out`
    /// (cleared), and the role's cells go to `out`. `buffers` is working space (any contents).
    ///
    /// The positions are taken a block at a time, so that the working cells of a block stay in
    /// the processor's nearest cache whatever the number of positions (the same cells).
    pub(crate) fn values(
        &self,
        market: &ColumnOf<'_>,
        positions: &[PositionContext<'_>],
        snapshot: &dyn Fn(u8) -> Reason,
        buffers: &mut Buffers,
        out: &mut Vec<Cell>,
    ) {
        #[cfg(feature = "test-hooks")]
        positions.iter().for_each(crate::probe::see);
        let Buffers { stack, free } = buffers;
        out.clear();
        let mut from = 0;
        while from < positions.len() {
            let range = from..(from + VALUES_BLOCK).min(positions.len());
            from = range.end;
            let block = &positions[range.clone()];
            for step in &self.steps {
                let mut cells = free.pop().unwrap_or_default();
                cells.clear();
                match step {
                    Step::Market(k) => market(*k, range.clone(), &mut cells),
                    Step::Constant(v) => cells.resize(block.len(), Ok(*v)),
                    Step::Field(field) => cells.extend(
                        block
                            .iter()
                            .map(|position| field_cell(*field, position, snapshot)),
                    ),
                    Step::Unary(op) => {
                        let x = stack.pop().expect("an operand");
                        op.cells(&x, None, &mut cells);
                        free.push(x);
                    }
                    Step::Binary(op) => {
                        let y = stack.pop().expect("a second operand");
                        let x = stack.pop().expect("an operand");
                        op.cells(&x, Some(&y), &mut cells);
                        free.push(x);
                        free.push(y);
                    }
                    Step::Select(op) => {
                        let otherwise = stack.pop().expect("an else branch");
                        let then = stack.pop().expect("a then branch");
                        let condition = stack.pop().expect("a condition");
                        cells.extend(
                            condition
                                .iter()
                                .zip(then.iter().zip(&otherwise))
                                .map(|(&c, (&a, &b))| op.cell3(c, a, b)),
                        );
                        free.push(condition);
                        free.push(then);
                        free.push(otherwise);
                    }
                }
                stack.push(cells);
            }
            let root = stack.pop().expect("the root's cells");
            out.extend_from_slice(&root);
            free.push(root);
        }
    }

    fn cell(
        &self,
        id: NodeId,
        market: &dyn Fn(usize) -> Cell,
        position: &PositionContext<'_>,
        snapshot: &dyn Fn(u8) -> Reason,
        cells: &mut Vec<Option<Cell>>,
    ) -> Cell {
        if let Some(cell) = cells[id] {
            return cell;
        }
        let cell = match self.pieces[id].as_ref().expect("a piece of the layer") {
            Piece::Market(k) => market(*k),
            Piece::Constant(v) => Ok(*v),
            Piece::Field(field) => field_cell(*field, position, snapshot),
            Piece::Operation(x, y, op) => {
                let x = self.cell(*x, market, position, snapshot, cells);
                let y = y.map(|y| self.cell(y, market, position, snapshot, cells));
                op.cell(x, y)
            }
            Piece::Select(c, a, b, op) => {
                let c = self.cell(*c, market, position, snapshot, cells);
                let a = self.cell(*a, market, position, snapshot, cells);
                let b = self.cell(*b, market, position, snapshot, cells);
                op.cell3(c, a, b)
            }
        };
        cells[id] = Some(cell);
        cell
    }
}

/// The `|` nodes of the chain of top-level `|`s from `root` (empty when `root` is not a `|`).
fn or_chain(nodes: &[qrp_dsl::Node], root: NodeId) -> std::collections::HashSet<NodeId> {
    let mut chain = std::collections::HashSet::new();
    let mut open = vec![root];
    while let Some(id) = open.pop() {
        if let NodeKind::Binary(qrp_dsl::BinaryOp::Or, a, b) = nodes[id].kind {
            chain.insert(id);
            open.push(a);
            open.push(b);
        }
    }
    chain
}

/// The pieces under `root` in post-order (operands before their operation, the first
/// operand first).
fn post_order(root: NodeId, pieces: &[Option<Piece>]) -> Vec<Step> {
    let mut steps = Vec::new();
    // (node, whether its operands are done)
    let mut open = vec![(root, false)];
    while let Some((id, done)) = open.pop() {
        match pieces[id].as_ref().expect("a piece of the layer") {
            Piece::Market(k) => steps.push(Step::Market(*k)),
            Piece::Constant(v) => steps.push(Step::Constant(*v)),
            Piece::Field(field) => steps.push(Step::Field(*field)),
            Piece::Select(c, a, b, op) => {
                if done {
                    steps.push(Step::Select(op.clone()));
                } else {
                    open.push((id, true));
                    open.extend([(*b, false), (*a, false), (*c, false)]);
                }
            }
            Piece::Operation(x, y, op) => {
                if done {
                    steps.push(match y {
                        None => Step::Unary(op.clone()),
                        Some(_) => Step::Binary(op.clone()),
                    });
                } else {
                    open.push((id, true));
                    if let Some(y) = y {
                        open.push((*y, false));
                    }
                    open.push((*x, false));
                }
            }
        }
    }
    steps
}

fn field_cell(
    field: PositionField,
    position: &PositionContext<'_>,
    snapshot: &dyn Fn(u8) -> Reason,
) -> Cell {
    let value = match field {
        PositionField::BarsHeld => position.bars_held as f64,
        PositionField::EntryPrice => position.entry_price,
        PositionField::FirstEntryPrice => position.first_entry_price,
        PositionField::HighSinceEntry => position.high_since_entry,
        PositionField::LowSinceEntry => position.low_since_entry,
        PositionField::CloseHighSinceEntry => position.close_high_since_entry,
        PositionField::Lots => position.lots as f64,
        PositionField::Stage => f64::from(position.stage),
        PositionField::Track(_) => unreachable!("a track is read as a snapshot cell"),
        PositionField::Snapshot(k) => match position.snapshot.get(k) {
            Some(cell) if cell.unknown == 0 => cell.value,
            Some(cell) => return Err(snapshot(cell.unknown)),
            // A position opened without the snapshots (none were set): unknown.
            None => return Err(Reason::MissingValue),
        },
    };
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Reason::NonFiniteResult)
    }
}
