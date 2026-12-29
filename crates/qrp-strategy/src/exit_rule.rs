//! A Strategy's Exit and exit1 on their own (strategy.md §4.5), for a measure that holds one
//! position per decision row instead of running the engine (qql.md `exit_return`): the same
//! checks and the same split into the market series evaluated over the period and the
//! pointwise layer computed with the held position, so that an exit decides as it does in
//! a Preview.

use qrp_dsl::{Cell, ParamValue, Program, Reason};
use qrp_engine::PositionContext;

use crate::area::reason_of;
use crate::dead_branch::{self, DeadBranch, DeadRole, Reach};
use crate::definition::{
    Definition, Role, RoleDiagnostic, Snapshot, Strategy, Threshold, Track, constant_entry,
};
use crate::position::Buffers;

/// The Entry an [`ExitRule`] compiles with (the rule has none; it is never evaluated): a
/// score of the primary input's close, which every Strategy may read.
/// The cells of one decision of an [`ExitRule`] for a held position.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ExitCells {
    pub exit: Cell,
    /// The exit1, when the rule has one and it is computed (the first stage is still to
    /// sell and two lots or more are held).
    pub exit1: Option<Cell>,
}

impl ExitCells {
    /// Whether the Exit holds (sell everything).
    pub fn exit_true(&self) -> bool {
        matches!(self.exit, Ok(v) if v != 0.0)
    }

    /// Whether the first stage sells: the exit1 holds and the Exit does not.
    pub fn stage1(&self) -> bool {
        !self.exit_true() && matches!(self.exit1, Some(Ok(v)) if v != 0.0)
    }
}

/// The working space of [`ExitRule::decide`] and [`ExitRule::decide_many`].
#[derive(Default)]
pub struct Scratch {
    stack: Vec<Cell>,
    buffers: Buffers,
    exit: Vec<Cell>,
    exit1: Vec<Cell>,
}

/// An Exit (and exit1) checked with its shared declarations.
#[derive(Clone, Debug)]
pub struct ExitRule {
    strategy: Strategy,
    close_high: bool,
    high: bool,
    low: bool,
}

impl ExitRule {
    /// Checks `exit` and `exit1` under `declarations` (the `$parameter`, `import` and
    /// `snapshot` lines) as a Strategy's. Diagnostics are a Strategy's (`role: None` for the
    /// declarations).
    pub fn compile(
        declarations: &str,
        exit: &str,
        exit_held: Option<&str>,
        exit1: Option<&str>,
        parameters: &[(&str, ParamValue)],
        lookup: &dyn qrp_dsl::expand::FeatureLookup,
    ) -> Result<ExitRule, Vec<RoleDiagnostic>> {
        let definition = Definition {
            exit_signal: None,
            exit_threshold: None,
            declarations: declarations.to_owned(),
            filter: None,
            entry: constant_entry(declarations),
            selection: None,
            exit: exit.to_owned(),
            exit_held: exit_held.map(str::to_owned),
            exit1: exit1.map(str::to_owned),
            entry_threshold: Threshold::Value(0.5),
            exit1_ratio: None,
            exit_more_ratios: Vec::new(),
            chart_reads: Vec::new(),
        };
        let expansion = definition.expand(lookup)?;
        let strategy = Strategy::compile(&expansion.definition, parameters).map_err(|found| {
            let found = found.into_iter().map(|d| expansion.locate(d));
            found
                .into_iter()
                .filter(|d| d.role != Some(Role::Entry))
                .collect::<Vec<_>>()
        })?;
        Ok(ExitRule::new(
            strategy,
            declarations,
            &[exit, exit_held.unwrap_or_default()],
            exit1,
        ))
    }

    /// The branches of the exit that `exit_return` can never take, for a position of `lots` lots
    /// judged up to `horizon` (see [`crate::dead_branch`]): in the Exit that reads the position,
    /// in exit1, and in the expression and the condition of each track.
    pub fn dead_branches(&self, horizon: usize, lots: u64) -> Vec<DeadBranch> {
        let reach = Reach {
            has_exit1: self.has_exit1(),
            horizon,
            lots,
        };
        let mut found = Vec::new();
        dead_branch::dead_branches(&self.strategy.exit, &DeadRole::ExitHeld, reach, &mut found);
        if let Some(exit1) = &self.strategy.exit1 {
            dead_branch::dead_branches(exit1, &DeadRole::Exit1, reach, &mut found);
        }
        for track in &self.strategy.tracks {
            let role = DeadRole::Track(track.name.clone());
            dead_branch::dead_branches(track.value.program(), &role, reach, &mut found);
            if let Some(when) = &track.when {
                dead_branch::dead_branches(when.program(), &role, reach, &mut found);
            }
        }
        found
    }

    /// Whether the rule has an exit1 that sells nothing for `lots` lots (half of one lot is no
    /// lot): it is judged on no day.
    pub fn exit1_never_sells(&self, lots: u64) -> bool {
        self.has_exit1() && lots / 2 < 1
    }

    /// The Exit and exit1 of a checked Strategy (`definition`'s, which it reads by the text).
    pub fn of(strategy: Strategy, definition: &Definition) -> ExitRule {
        ExitRule::new(
            strategy,
            &definition.declarations,
            &[
                &definition.exit,
                definition.exit_held.as_deref().unwrap_or_default(),
            ],
            definition.exit1.as_deref(),
        )
    }

    fn new(
        strategy: Strategy,
        declarations: &str,
        exits: &[&str],
        exit1: Option<&str>,
    ) -> ExitRule {
        // By the text: a rule that names it may read it (a false positive only costs work).
        let name = "close_high_since_entry";
        let close_high = [Some(declarations), exit1]
            .into_iter()
            .flatten()
            .chain(exits.iter().copied())
            .any(|text| text.contains(name));
        let reads = |name: &str| {
            [Some(declarations), exit1]
                .into_iter()
                .flatten()
                .chain(exits.iter().copied())
                .any(|text| text.contains(name))
        };
        ExitRule {
            strategy,
            close_high,
            high: reads("position.high_since_entry"),
            low: reads("position.low_since_entry"),
        }
    }

    /// The series [`ExitRule::decide`] reads, in its order: the Exit (or, when it reads the
    /// held position, its market subexpressions), the exit1's market subexpressions and the
    /// snapshots. Each is a market value of every instrument over the period, evaluated
    /// without the universe's mask (the Exit side of a Strategy).
    pub fn columns(&self) -> Vec<&Program> {
        let mut columns = Vec::new();
        match &self.strategy.exit_layer {
            None => columns.push(&self.strategy.exit),
            Some(layer) => columns.extend(layer.markets.iter()),
        }
        if let Some(layer) = &self.strategy.exit1_layer {
            columns.extend(layer.markets.iter());
        }
        columns.extend(self.strategy.snapshots.iter().map(|s| &s.program));
        for track in &self.strategy.tracks {
            columns.extend(track.markets());
        }
        // Last, so that no other column moves: the Exit of the market (see
        // [`ExitRule::market_exit_column`]).
        columns.extend(self.strategy.buy_exit.iter());
        columns
    }

    /// The index in [`ExitRule::columns`] of the Exit of the market: the Exit an instrument not
    /// held is decided by (strategy.md §4.3), which stops a buy. `None` when no Exit does
    /// (only an `exit_held` is written).
    pub fn market_exit_column(&self) -> Option<usize> {
        match (&self.strategy.exit_layer, &self.strategy.buy_exit) {
            (None, _) => Some(0),
            (Some(_), Some(_)) => Some(self.columns().len() - 1),
            (Some(_), None) => None,
        }
    }

    /// The index in [`ExitRule::columns`] of the first snapshot.
    pub fn snapshot_start(&self) -> usize {
        let markets =
            |layer: &Option<crate::position::Layer>| layer.as_ref().map_or(0, |l| l.markets.len());
        // Without a position-reading Exit, the Exit itself is the one column.
        let exit = match &self.strategy.exit_layer {
            None => 1,
            Some(layer) => layer.markets.len(),
        };
        exit + markets(&self.strategy.exit1_layer)
    }

    /// Whether the rule may read `position.close_high_since_entry` (when not, a measure need
    /// not follow it).
    pub fn reads_close_high(&self) -> bool {
        self.close_high
    }

    /// Whether the rule may read `position.high_since_entry` (by the text).
    pub fn reads_high(&self) -> bool {
        self.high
    }

    /// Whether the rule may read `position.low_since_entry` (by the text).
    pub fn reads_low(&self) -> bool {
        self.low
    }

    /// The tracks, whose columns follow the snapshots' ([`ExitRule::track_start`]).
    pub fn tracks(&self) -> &[Track] {
        &self.strategy.tracks
    }

    /// The index in [`ExitRule::columns`] of the first market subexpression of track `t`.
    pub fn track_start(&self, t: usize) -> usize {
        self.snapshot_start()
            + self.strategy.snapshots.len()
            + self.strategy.tracks[..t]
                .iter()
                .map(Track::market_count)
                .sum::<usize>()
    }

    /// The snapshots, whose values are the last [`ExitRule::columns`].
    pub fn snapshots(&self) -> &[Snapshot] {
        &self.strategy.snapshots
    }

    /// The lots the first stage sells of `lots` held (strategy.md §4.5): 0 means it does not
    /// fire, and the exit1 is not computed.
    pub fn first_stage_lots(&self, lots: u64) -> u64 {
        qrp_engine::first_stage_lots(lots, self.strategy.allocation.exit1_ratio)
    }

    /// [`ExitRule::first_stage_lots`] for a position that may have added to its first BUY: the
    /// share counts from the lots of the first BUY (`entered`) and leaves one lot of `held`.
    pub fn stage_lots(&self, entered: u64, held: u64) -> u64 {
        qrp_engine::stage_lots(entered, held, self.strategy.allocation.exit1_ratio)
    }

    /// Whether the Strategy gives the first stage a share of its own, other than the default
    /// half (a half written out is the default: it must be followed the same way).
    pub fn has_exit1_ratio(&self) -> bool {
        matches!(self.strategy.allocation.exit1_ratio, Some(r) if r != 0.5)
    }

    pub fn has_exit1(&self) -> bool {
        self.strategy.exit1_layer.is_some()
    }

    /// The decision at D for a held position: `column(k)` is the cell of column `k` for the
    /// instrument at D. The exit1 is computed only while `position.stage` is 0 with a first stage
    /// that sells at least one lot (strategy.md §4.5).
    ///
    /// `scratch` is working space kept between decisions (any value; it is not read).
    pub fn decide(
        &self,
        column: &dyn Fn(usize) -> Cell,
        position: &PositionContext<'_>,
        scratch: &mut Scratch,
    ) -> ExitCells {
        let snapshot = |code: u8| reason_of(code);
        let cells = &mut scratch.stack;
        let (exit, markets) = match &self.strategy.exit_layer {
            None => (column(0), 1),
            Some(layer) => (
                layer.value(&|m| column(m), position, &snapshot, cells),
                layer.markets.len(),
            ),
        };
        let exit1 = self
            .strategy
            .exit1_layer
            .as_ref()
            .filter(|_| {
                position.stage == 0 && self.stage_lots(position.entered_lots, position.lots) >= 1
            })
            .map(|layer| layer.value(&|m| column(markets + m), position, &snapshot, cells));
        ExitCells { exit, exit1 }
    }

    /// [`ExitRule::decide`] of several held positions at once, into `out` (cleared):
    /// `column(k, range, cells)` writes column `k`'s cell of each position of `range` into
    /// `cells` (cleared).
    pub fn decide_many(
        &self,
        column: &crate::position::ColumnOf<'_>,
        positions: &[PositionContext<'_>],
        scratch: &mut Scratch,
        out: &mut Vec<ExitCells>,
    ) {
        let snapshot = |code: u8| reason_of(code);
        let Scratch {
            buffers,
            exit,
            exit1,
            ..
        } = scratch;
        let markets = match &self.strategy.exit_layer {
            None => {
                exit.clear();
                column(0, 0..positions.len(), exit);
                1
            }
            Some(layer) => {
                layer.values(
                    &|m, range, cells| column(m, range, cells),
                    positions,
                    &snapshot,
                    buffers,
                    exit,
                );
                layer.markets.len()
            }
        };
        let first_stage =
            |p: &PositionContext<'_>| p.stage == 0 && self.stage_lots(p.entered_lots, p.lots) >= 1;
        let layer1 = self
            .strategy
            .exit1_layer
            .as_ref()
            .filter(|_| positions.iter().any(first_stage));
        if let Some(layer) = layer1 {
            layer.values(
                &|m, range, cells| column(markets + m, range, cells),
                positions,
                &snapshot,
                buffers,
                exit1,
            );
        }
        out.clear();
        out.extend(positions.iter().enumerate().map(|(p, position)| ExitCells {
            exit: exit[p],
            exit1: (layer1.is_some() && first_stage(position)).then(|| exit1[p]),
        }));
    }
}

/// The cell of a series' value: unknown when it is not finite.
pub fn cell_of(value: f64) -> Cell {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Reason::MissingValue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DECLARATIONS: &str = "import primary jquants.equity.daily as s\nsnapshot mid = rolling_mean(s.adj_close, 20) * s.close / s.adj_close";

    #[test]
    fn a_two_stage_exit_splits_into_its_market_series() {
        let rule = ExitRule::compile(
            DECLARATIONS,
            "",
            Some("position.stage == 0 & s.close < position.snap.mid | position.stage == 1 & s.close < rolling_mean(s.adj_close, 20) * s.close / s.adj_close | position.bars_held >= 39"),
            Some("s.close >= position.entry_price * 3 - position.snap.mid * 2"),
            &[],
            &qrp_dsl::expand::NoFeatures,
        )
        .unwrap();
        assert!(rule.has_exit1());
        assert_eq!(rule.snapshots().len(), 1);
        // The Exit's two market series (the close twice is one series? no: each market
        // subexpression is its own), the exit1's close and the snapshot.
        let columns = rule.columns();
        assert!(columns.len() >= 3, "{}", columns.len());
    }

    #[test]
    fn an_exit_without_the_position_is_one_series() {
        let rule = ExitRule::compile(
            "import primary jquants.equity.daily as s",
            "s.close < rolling_mean(s.close, 20)",
            None,
            None,
            &[],
            &qrp_dsl::expand::NoFeatures,
        )
        .unwrap();
        assert_eq!(rule.columns().len(), 1);
        let cells = rule.decide(
            &|_| Ok(1.0),
            &PositionContext {
                bars_held: 0,
                entry_price: 100.0,
                first_entry_price: 100.0,
                high_since_entry: 100.0,
                low_since_entry: 100.0,
                close_high_since_entry: 100.0,
                lots: 1,
                entered_lots: 1,
                stage: 0,
                snapshot: &[],
            },
            &mut Scratch::default(),
        );
        assert!(cells.exit_true());
        assert_eq!(cells.exit1, None);
    }

    /// Three-valued logic: an unknown snapshot does not keep a time limit from selling.
    #[test]
    fn an_unknown_snapshot_does_not_block_the_time_limit() {
        let rule = ExitRule::compile(
            DECLARATIONS,
            "",
            Some("s.close < position.snap.mid | position.bars_held >= 19"),
            None,
            &[],
            &qrp_dsl::expand::NoFeatures,
        )
        .unwrap();
        let unknown = [qrp_engine::SnapshotCell {
            value: f64::NAN,
            unknown: 1,
        }];
        let at = |bars_held: u64| {
            rule.decide(
                &|_| Ok(100.0),
                &PositionContext {
                    bars_held,
                    entry_price: 100.0,
                    first_entry_price: 100.0,
                    high_since_entry: 100.0,
                    low_since_entry: 100.0,
                    close_high_since_entry: 100.0,
                    lots: 1,
                    entered_lots: 1,
                    stage: 0,
                    snapshot: &unknown,
                },
                &mut Scratch::default(),
            )
        };
        assert!(at(19).exit_true());
        assert!(at(18).exit.is_err());
    }
}
