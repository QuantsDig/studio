//! The day loop of a Preview (strategy.md §4): one quantity-engine step per observation day
//! over the facts of the roles, and the cells of the held positions.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::ops::{ControlFlow, Range};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use qrp_data::{BarColumns, Date, DelistingGate, Relations, Selection, View, profile, schedule};
use qrp_dsl::Reason;
use qrp_engine::{
    Candidate, Decimal, Engine, Instrument, LotDecision, Moment, PositionContext, Quotes,
    SnapshotCell, Withheld, stage_lots,
};

use crate::area::{
    AdjustmentRow, CellRecord, DECISIONS, HELD, Layout, Outcome, POSITIONS, PositionRecord,
    QUALIFICATIONS, RoleBlock, Stream, Summary, VolumeLimitRow, reason_byte, reason_of,
};
use crate::blocks::{BlockFiles, PassBlocks, SharedFacts, WindowBlocks};
use crate::definition::{Role, Strategy, Track};
use crate::facts::{
    self, Common, Day, EXIT_KNOWN, Group, Inputs, Pipeline, Prices, QUALIFIED, SetRoles,
    Thresholds, carried_as_null, decision_row, unsure,
};
use crate::position::Layer;
use crate::preview::{
    DayEvent, PreviewError, Records, SessionQuotes, cancelled_at, data_error, engine_error, f64_of,
    io_error, next_session,
};
use crate::report::Report;

/// The buffer of `decisions.bin`: a day's row is one byte per instrument, so that a write
/// call moves many days.
const DECISIONS_BUFFER: usize = 1 << 20;

/// The day loop of one set over its role files and the candidate qualification, then the
/// summary. The days are taken block by block ([`Layout`]): a block's Data Plane files are
/// mapped, and its role and qualification cells read, only while its days are decided.
/// In a block, the facts of the days that do not depend on the engine are built a group of
/// days at a time ([`facts`]), the next groups on the job's extra lanes while this thread
/// runs the engine over the current one.
///
/// The loop runs over the days `span` of the period (all of them for a Preview of the
/// period) from `initial_cash`: the Preview of those days alone, over the period's role and
/// qualification files in `roles` (the area itself for a Preview of the period).
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_days<'v>(
    view: &'v View,
    engine: Engine,
    initial_cash: Decimal,
    roles: &Path,
    area: &Path,
    ids: &[&str],
    days: &[Date],
    span: Range<usize>,
    layout: &Layout,
    strategy: &Strategy,
    later: &[(usize, &Strategy)],
    shared_facts: Option<&SharedFacts>,
    window_blocks: Option<&WindowBlocks<'v>>,
    records: Records<'_>,
    on_day: &mut dyn FnMut(DayEvent<'_>) -> ControlFlow<()>,
) -> Result<Summary, PreviewError> {
    let started = profile::start();
    let threshold = strategy.entry_threshold;
    // The threshold of each day of the layout, when the versions that take turns differ in it.
    let day_thresholds: Option<Vec<f64>> = later
        .iter()
        .any(|(_, s)| s.entry_threshold.to_bits() != threshold.to_bits())
        .then(|| {
            let mut by_day = vec![threshold; days.len()];
            for &(k, s) in later {
                let from = (span.start + k).min(days.len());
                by_day[from..].fill(s.entry_threshold);
            }
            by_day
        });
    let blocks = layout.blocks_of(span.clone());
    let mut pass = PassBlocks {
        facts: shared_facts,
        blocks: window_blocks,
        next: blocks.start,
        end: blocks.end,
    };
    // The span's days: the Preview's own (its day 0 is the span's first).
    let own_days = &days[span.clone()];
    // The windows that read a block another window has loaded open nothing.
    let mut files: Option<BlockFiles> = None;
    let n = ids.len();
    let volume_records = engine.records_volume();
    let margin = engine.on_margin();
    let mut state = DayLoop {
        engine,
        report: Report::create(
            area,
            ids,
            f64_of(initial_cash),
            strategy,
            records,
            volume_records,
            margin,
        )
        .map_err(io_error)?,
        decisions: if records.all() {
            Some(BufWriter::with_capacity(
                DECISIONS_BUFFER,
                File::create(area.join(DECISIONS)).map_err(io_error)?,
            ))
        } else {
            None
        },
        ids,
        days: own_days,
        next_session: own_days.last().map_or(Date(0), |&d| next_session(view, d)),
        rows_through: view
            .relation_coverage()
            .first()
            .and_then(|daily| daily.range)
            .map_or(Date(i32::MIN), |(_, last)| last),
        threshold,
        decided: vec![0u8; n],
        scaled: Vec::new(),
        carried: Vec::new(),
        held: Vec::new(),
        candidates: Vec::new(),
        purchases: vec![0; n.div_ceil(64)],
        ranks: vec![0; n],
        admitted: Vec::new(),
        exit_layer: strategy.exit_layer.as_ref(),
        exit1_layer: strategy.exit1_layer.as_ref(),
        tracks: TrackSet {
            tracks: &strategy.tracks,
            base: strategy.snapshots.len(),
        },
        later,
        switched: 0,
        positions: if strategy.reads_position() {
            Some(if records.all() {
                Stream::create(area, POSITIONS).map_err(io_error)?
            } else {
                Stream::off()
            })
        } else {
            None
        },
        positional: Vec::new(),
        decision_phase: false,
        gate: DelistingGate::new(view, ids),
    };
    let (mut facts_time, mut facts_built) = (std::time::Duration::ZERO, 0);
    for b in blocks {
        let block = layout.block(b);
        let block_days = block.len();
        // The block's days in the span, from the block's first day.
        let inside =
            span.start.max(block.start) - block.start..span.end.min(block.end) - block.start;
        let (from, to) = (days[block.start], days[block.end - 1]);
        let relations = Relations {
            daily_market: true,
            daily_adjustment: true,
            ..Relations::default()
        };
        let mut load = || {
            let files = match &mut files {
                Some(files) => files,
                empty => empty.insert(BlockFiles::open(roles, strategy)?),
            };
            let map = || view.window(from, to, relations).map_err(data_error);
            let window = match window_blocks.and_then(|shared| shared.windows.as_deref()) {
                Some(shared) => shared.window(b, map)?,
                None => Arc::new(map()?),
            };
            files.load(window, n, block.clone())
        };
        let data = match window_blocks {
            Some(shared) => shared.data(b, load)?,
            None => Arc::new(load()?),
        };
        let bars = data.window.daily_market(ids, from, to);
        let factors = data.window.daily_adjustment(ids, from, to);
        let prices = Prices::new(&bars, &days[block.clone()]);
        let inputs = Inputs {
            instruments: n,
            block_days,
            qualified: &data.qualified,
            exit: &data.exit,
            prices: &prices,
        };
        let set = SetRoles {
            filter: data.filter.as_ref(),
            entry: &data.entry,
            selection: data.selection.as_ref(),
            thresholds: match &day_thresholds {
                Some(by_day) => Thresholds::Days(&by_day[block.clone()]),
                None => Thresholds::One(threshold),
            },
        };
        // The facts this set shares with the sets of its Exit, built by the first of them.
        let common = shared_facts.map(|shared| {
            let started = profile::start();
            let common = shared.block(b, || Common::build(&inputs));
            if let Some(started) = started {
                facts_time += started.elapsed();
            }
            common
        });
        let cells = BlockCells {
            days: block_days,
            qualified: &data.qualified,
            filter: set.filter,
            entry: &data.entry,
            selection: set.selection,
            exit: &data.exit,
            exit_markets: &data.positions[0],
            exit1_markets: &data.positions[1],
            snapshots: &data.positions[2],
            track_markets: &data.positions[3],
            bars: &bars,
            factors: &factors,
        };
        // The windows of a set read one set of facts of the block: a day's facts are the same
        // in every window that has the day.
        if let (Some(shared), Some(common)) = (window_blocks, &common) {
            let started = profile::start();
            let whole = shared.facts(b, || {
                let mut whole = Group::default();
                whole.apply(0, block_days, common, &set);
                whole
            });
            if let Some(started) = started {
                facts_time += started.elapsed();
            }
            facts_built += 1;
            for day in inside {
                // A safe point at every day, as below.
                schedule::checkpoint();
                let facts = whole.day(day, Some(common));
                let k = block.start + day - span.start;
                state
                    .day(k, day, &facts, &cells, on_day)
                    .map_err(|error| state.tagged(error, k))?;
            }
            pass.passed(b);
            continue;
        }
        let groups: Vec<Range<usize>> = facts::groups(inside.len())
            .map(|g| g.start + inside.start..g.end + inside.start)
            .collect();
        let build = |g: usize, group: &mut Group| {
            let days = &groups[g];
            match &common {
                Some(common) => group.apply(days.start, days.len(), common, &set),
                None => group.fused(days.start, days.len(), &inputs, &set),
            }
        };
        let pipeline = Pipeline::new(groups.len(), &build);
        let lanes = if groups.len() > 1 {
            schedule::lanes(facts::LANES.min(groups.len() - 1))
        } else {
            Vec::new()
        };
        let result = std::thread::scope(|scope| {
            for lane in lanes {
                let pipeline = &pipeline;
                scope.spawn(move || lane.run(|| pipeline.work()));
            }
            let mut run = || -> Result<(), PreviewError> {
                for (g, range) in groups.iter().enumerate() {
                    let group = pipeline.take(g);
                    for d in 0..range.len() {
                        // A safe point at every day (and so between the blocks): the
                        // engine's state and the block's mapped files stay as they are while
                        // the job is paused.
                        schedule::checkpoint();
                        let facts = group.day(d, common.as_deref());
                        let day = range.start + d;
                        let k = block.start + day - span.start;
                        state
                            .day(k, day, &facts, &cells, on_day)
                            .map_err(|error| state.tagged(error, k))?;
                    }
                    pipeline.give_back(group);
                }
                Ok(())
            };
            let result = run();
            pipeline.stop();
            result
        });
        facts_time += pipeline.built();
        facts_built += groups.len() as u64;
        result?;
        pass.passed(b);
    }
    let DayLoop {
        engine,
        mut report,
        mut decisions,
        positions,
        ..
    } = state;
    if let Some(decisions) = &mut decisions {
        decisions.flush().map_err(io_error)?;
    }
    if let Some(positions) = positions {
        positions.finish(records.durable()).map_err(io_error)?;
    }
    drop(decisions);
    profile::phase("preview.day_loop", started);
    schedule::checkpoint();
    if profile::enabled() {
        profile::emit("preview.day_facts", facts_time, facts_built);
    }
    if let (Some(sink), Some(values)) = (records.values(), report.values.take()) {
        let _ = sink.set(values);
    }
    let started = profile::start();
    let summary = report
        .finish(view, area, own_days, &engine, records.durable())
        .map_err(io_error);
    profile::phase("preview.finish", started);
    summary
}

/// The decision day (a [`Date`]'s number) whose decision stops with an injected error, for
/// tests; `i32::MIN` for none. A day that submits no BUY does not take the failing step.
#[cfg(feature = "test-hooks")]
static FAIL_DECISION: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(i32::MIN);

/// For tests: the decision of `day` stops, in every day loop of this process, with the error
/// `TEST_INJECTED_DECISION_FAILURE` (as the engine's errors of a decision do), until
/// `fail_decision_on(None)`.
#[cfg(feature = "test-hooks")]
pub fn fail_decision_on(day: Option<Date>) {
    FAIL_DECISION.store(day.map_or(i32::MIN, |d| d.0), Ordering::Relaxed);
}

/// Whether every day is decided cell by cell (as a day whose facts hold a cell that stops
/// the Preview), for tests that compare the column day loop with it.
pub(crate) static CELL_BY_CELL: AtomicBool = AtomicBool::new(false);

/// For tests: decides every day of every day loop in this process cell by cell, from the
/// role files and price rows, instead of from the facts of the days, and looks the pending
/// orders' opens up one by one. The results are the same; the column day loop is checked
/// against this one.
#[doc(hidden)]
pub fn decide_cell_by_cell(on: bool) {
    CELL_BY_CELL.store(on, Ordering::Relaxed);
}

/// What the days of one block read besides their facts.
struct BlockCells<'b> {
    /// The block's number of days.
    days: usize,
    /// The block's qualification bytes, lane-major.
    qualified: &'b [u8],
    filter: Option<&'b RoleBlock>,
    entry: &'b RoleBlock,
    selection: Option<&'b RoleBlock>,
    exit: &'b RoleBlock,
    /// The columns of the decisions that read the held position: the Exit's and the
    /// exit1's market subexpressions and the snapshots.
    exit_markets: &'b [RoleBlock],
    exit1_markets: &'b [RoleBlock],
    snapshots: &'b [RoleBlock],
    /// The market subexpressions of the tracks, the first track's first.
    track_markets: &'b [RoleBlock],
    bars: &'b Selection<'b>,
    factors: &'b Selection<'b>,
}

/// The state of one set's day loop: the engine, the report and buffers reused every day.
struct DayLoop<'a> {
    engine: Engine,
    report: Report<'a>,
    decisions: Option<BufWriter<File>>,
    ids: &'a [&'a str],
    days: &'a [Date],
    threshold: f64,
    /// The day's decision row.
    decided: Vec<u8>,
    /// The day's closes restated per the run's trading unit, in a run where an instrument
    /// trades in another unit (`Engine::has_units`); unused otherwise.
    scaled: Vec<f64>,
    carried: Vec<Instrument>,
    held: Vec<Candidate>,
    candidates: Vec<Candidate>,
    /// The day's purchases (the candidates the cash check kept) as a bit per instrument, and
    /// per such instrument its purchase rank, with [`EXIT_KNOWN`] when its Exit is known.
    purchases: Vec<u64>,
    ranks: Vec<u32>,
    /// The purchases of a day decided cell by cell, with their scores.
    admitted: Vec<(f64, Instrument)>,
    /// The Exit when it reads the held position, and the exit1.
    exit_layer: Option<&'a Layer>,
    exit1_layer: Option<&'a Layer>,
    /// The tracks the held positions keep.
    tracks: TrackSet<'a>,
    /// The Strategies of the later versions of the same structure and the day (an index of
    /// this loop's days) each takes over from, in day order: from that day on the held side
    /// (`exit_layer`, `exit1_layer`, `tracks`) is theirs. Empty for a Preview of one version.
    later: &'a [(usize, &'a Strategy)],
    /// How many of `later` have taken over.
    switched: usize,
    /// [`POSITIONS`], when a decision reads the held position.
    positions: Option<Stream>,
    /// The day's held instruments whose decision read the position, in instrument order.
    positional: Vec<HeldCells>,
    /// Whether the current day passed the steps before its decision (the open, the close and
    /// the population check): an error after that is one of the decision, which a day that
    /// submits no BUY does not repeat.
    decision_phase: bool,
    /// The session after the last day, whose open the pending orders are estimated at.
    next_session: Date,
    /// The last day `daily_market` has a row of. A session without any row before it is one
    /// the exchange did not trade on (data.md §4.2, known-limits.md K37); one after it is a
    /// day not ingested yet.
    rows_through: Date,
    /// The delisting notices of `ids`: a holding whose notice is usable in a decision is
    /// sold.
    gate: DelistingGate,
}

/// The tracks of a Strategy and where its position keeps them: after `base` snapshot cells.
#[derive(Clone, Copy)]
struct TrackSet<'a> {
    tracks: &'a [Track],
    base: usize,
}

/// The cell of a snapshot or track whose value is unknown for lack of a value.
const NO_CELL: SnapshotCell = SnapshotCell {
    value: f64::NAN,
    unknown: Reason::MissingValue as u8 + 1,
};

/// Raises (`max`) or lowers the held instrument `i`'s tracks by the day's values of their
/// expressions, which read the position as the decision reads it (before today's update:
/// a track does not read tracks). A day on which an expression is unknown leaves the track
/// as it was; one never known is unknown with that day's reason.
fn update_tracks(
    engine: &mut Engine,
    tracks: TrackSet<'_>,
    block: &BlockCells<'_>,
    i: Instrument,
    day: usize,
) {
    let Some(position) = engine.position(i) else {
        return;
    };
    let updates = track_updates(tracks, block, i, day, &position);
    for (k, cell) in updates {
        engine.set_cell(i, k, cell, NO_CELL);
    }
}

/// [`update_tracks`] for each lot of a run that adds lots, each by its own position.
#[inline(never)]
fn update_lot_tracks(
    engine: &mut Engine,
    tracks: TrackSet<'_>,
    block: &BlockCells<'_>,
    i: Instrument,
    day: usize,
) {
    let updates: Vec<(u16, Vec<(usize, SnapshotCell)>)> = engine
        .lots(i)
        .iter()
        .map(|(lot, position)| (*lot, track_updates(tracks, block, i, day, position)))
        .collect();
    for (lot, cells) in updates {
        for (k, cell) in cells {
            engine.set_lot_cell(i, lot, k, cell, NO_CELL);
        }
    }
}

/// The new cells of the tracks of `position` (of instrument `i`) on the block's day `day`.
fn track_updates(
    tracks: TrackSet<'_>,
    block: &BlockCells<'_>,
    i: Instrument,
    day: usize,
    position: &PositionContext<'_>,
) -> Vec<(usize, SnapshotCell)> {
    let lane = i as usize;
    let mut stack = Vec::new();
    let mut offset = 0;
    let mut updates = Vec::with_capacity(tracks.tracks.len());
    for (t, track) in tracks.tracks.iter().enumerate() {
        let step = track.step(
            &|m| block.track_markets[offset + m].get(lane, day),
            position,
            &mut stack,
        );
        offset += track.market_count();
        // The condition does not hold: the track stays as it is.
        let Some(value) = step else {
            continue;
        };
        let k = tracks.base + t;
        let current = position
            .snapshot
            .get(k)
            .copied()
            .filter(|cell| cell.unknown == 0);
        let cell = match (value, current) {
            (Ok(v), Some(c)) => SnapshotCell {
                value: if track.max {
                    c.value.max(v)
                } else {
                    c.value.min(v)
                },
                unknown: 0,
            },
            (Ok(v), None) => SnapshotCell {
                value: v,
                unknown: 0,
            },
            (Err(_), Some(c)) => c,
            (Err(reason), None) => SnapshotCell {
                value: f64::NAN,
                unknown: reason_byte(Some(reason)),
            },
        };
        updates.push((k, cell));
    }
    updates
}

/// The cells of a held instrument's decision that read its position ([`held_cells`]).
#[derive(Clone, Copy, Debug)]
struct HeldCells {
    instrument: Instrument,
    /// The Exit that reads the held position (`None` when the Exit does not).
    exit: Option<Result<f64, Reason>>,
    /// The exit1 holds (the first stage is still to sell and two lots or more are held).
    exit1: bool,
    /// The exit1's unknown cell.
    exit1_reason: Option<Reason>,
    /// The first stage sells on the day: the exit1 holds and the Exit does not.
    stage1: bool,
    /// The first of the Exit's top-level `|` operands that holds (0 when none does).
    exit_term: u8,
}

impl HeldCells {
    fn exit_true(&self) -> bool {
        matches!(self.exit, Some(Ok(v)) if v != 0.0)
    }
}

/// The cells of held instrument `i`'s decision on the block's day `day` that read its
/// position (`None` unless held, or when no decision reads it), written to `positions` as
/// the record of period day `k`.
#[allow(clippy::too_many_arguments)]
fn held_cells(
    engine: &mut Engine,
    exit_layer: Option<&Layer>,
    exit1_layer: Option<&Layer>,
    tracks: TrackSet<'_>,
    block: &BlockCells<'_>,
    positions: &mut Option<Stream>,
    i: Instrument,
    day: usize,
    k: usize,
) -> Result<Option<HeldCells>, PreviewError> {
    let Some(stream) = positions else {
        return Ok(None);
    };
    if engine.position(i).is_none() {
        return Ok(None);
    }
    if engine.adds_lots() {
        return held_lot_cells(
            engine,
            exit_layer,
            exit1_layer,
            tracks,
            block,
            stream,
            i,
            day,
            k,
        );
    }
    if !tracks.tracks.is_empty() {
        update_tracks(engine, tracks, block, i, day);
    }
    let Some(position) = engine.position(i) else {
        return Ok(None);
    };
    let lane = i as usize;
    let snapshot = |code: u8| reason_of(code);
    let exit = exit_layer.map(|layer| {
        layer.eval(
            &|m| block.exit_markets[m].get(lane, day),
            &position,
            &snapshot,
        )
    });
    let exit1 = exit1_layer
        .filter(|_| {
            position.stage < engine.stage_count()
                && stage_lots(
                    position.entered_lots,
                    position.lots,
                    engine.stage_ratio(position.stage),
                ) >= 1
        })
        .map(|layer| {
            layer
                .eval(
                    &|m| block.exit1_markets[m].get(lane, day),
                    &position,
                    &snapshot,
                )
                .value
        });
    stream
        .append(&PositionRecord {
            day: k,
            lane,
            lot: 0,
            exit: exit.as_ref().map(|cells| CellRecord::of(cells.value)),
            terms: exit
                .as_ref()
                .map(|cells| cells.terms.iter().map(|c| CellRecord::of(*c)).collect())
                .unwrap_or_default(),
            exit1: exit1.map(CellRecord::of),
            bars_held: position.bars_held,
            entry_price: position.entry_price,
            first_entry_price: position.first_entry_price,
            high_since_entry: position
                .high_since_entry
                .is_finite()
                .then_some(position.high_since_entry),
            lots: position.lots,
            stage: position.stage,
        })
        .map_err(io_error)?;
    let exit_term = exit
        .as_ref()
        .and_then(|cells| {
            cells
                .terms
                .iter()
                .position(|c| matches!(c, Ok(v) if *v != 0.0))
        })
        .map_or(0, |k| k.min(usize::from(u8::MAX)) as u8);
    let cells = HeldCells {
        instrument: i,
        exit_term,
        exit: exit.map(|cells| cells.value),
        exit1: matches!(exit1, Some(Ok(v)) if v != 0.0),
        exit1_reason: exit1.and_then(Result::err),
        stage1: false,
    };
    Ok(Some(HeldCells {
        stage1: cells.exit1 && !cells.exit_true(),
        ..cells
    }))
}

/// [`held_cells`] of a run that adds lots: the Exit is judged for each lot by its own position
/// (its fill price, stops and stage), each lot has its own record, and the engine is told which
/// lots it holds for ([`Engine::set_lot_decisions`]). The first stage is the holding's: judged
/// once, on the holding as one position ([`Engine::stage_position`]), and recorded with the
/// oldest lot, which it sells first. The cells returned are the instrument's: its Exit holds
/// when a lot's does, and is unknown when a lot's is and none holds; its first stage holds
/// when the holding's does.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn held_lot_cells(
    engine: &mut Engine,
    exit_layer: Option<&Layer>,
    exit1_layer: Option<&Layer>,
    tracks: TrackSet<'_>,
    block: &BlockCells<'_>,
    stream: &mut Stream,
    i: Instrument,
    day: usize,
    k: usize,
) -> Result<Option<HeldCells>, PreviewError> {
    if !tracks.tracks.is_empty() {
        update_lot_tracks(engine, tracks, block, i, day);
    }
    let lane = i as usize;
    let snapshot = |code: u8| reason_of(code);
    let mut decisions = Vec::new();
    // The next stage of the holding, judged once (when it has a stage left and two lots or more
    // to sell from).
    let stage_cells = exit1_layer.and_then(|layer| {
        let position = engine.stage_position(i)?;
        let ratio = engine.stage_ratio(position.stage);
        (position.stage < engine.stage_count()
            && stage_lots(position.entered_lots, position.lots, ratio) >= 1)
            .then(|| {
                layer
                    .eval(
                        &|m| block.exit1_markets[m].get(lane, day),
                        &position,
                        &snapshot,
                    )
                    .value
            })
    });
    let mut oldest = true;
    // The instrument's Exit: true when a lot's is (with the operand of the first such lot),
    // else unknown when a lot's is, else false.
    let (mut holds, mut unknown, mut known) = (None::<f64>, None::<Reason>, None::<f64>);
    let mut exit_term = 0_u8;
    for (lot, position) in engine.lots(i) {
        let lot_exit = exit_layer.map(|layer| {
            layer.eval(
                &|m| block.exit_markets[m].get(lane, day),
                &position,
                &snapshot,
            )
        });
        let lot_exit1 = std::mem::take(&mut oldest).then_some(stage_cells).flatten();
        stream
            .append(&PositionRecord {
                day: k,
                lane,
                lot,
                exit: lot_exit.as_ref().map(|cells| CellRecord::of(cells.value)),
                terms: lot_exit
                    .as_ref()
                    .map(|cells| cells.terms.iter().map(|c| CellRecord::of(*c)).collect())
                    .unwrap_or_default(),
                exit1: lot_exit1.map(CellRecord::of),
                bars_held: position.bars_held,
                entry_price: position.entry_price,
                first_entry_price: position.first_entry_price,
                high_since_entry: position
                    .high_since_entry
                    .is_finite()
                    .then_some(position.high_since_entry),
                lots: position.lots,
                stage: position.stage,
            })
            .map_err(io_error)?;
        let term = lot_exit
            .as_ref()
            .and_then(|cells| {
                cells
                    .terms
                    .iter()
                    .position(|c| matches!(c, Ok(v) if *v != 0.0))
            })
            .map_or(0, |k| k.min(usize::from(u8::MAX)) as u8);
        let exit_holds = matches!(lot_exit.as_ref().map(|c| c.value), Some(Ok(v)) if v != 0.0);
        decisions.push(LotDecision {
            lot,
            exit: exit_holds,
            exit_term: term,
        });
        match lot_exit.map(|cells| cells.value) {
            Some(Ok(v)) if v != 0.0 => {
                if holds.is_none() {
                    (holds, exit_term) = (Some(v), term);
                }
            }
            Some(Ok(v)) => known = Some(v),
            Some(Err(reason)) => unknown = unknown.or(Some(reason)),
            None => {}
        }
    }
    let exit1 = matches!(stage_cells, Some(Ok(v)) if v != 0.0);
    let exit1_reason = stage_cells.and_then(Result::err);
    engine.set_lot_decisions(i, decisions, exit1);
    let exit = match (holds, unknown, known) {
        (Some(v), _, _) => Some(Ok(v)),
        (None, Some(reason), _) => Some(Err(reason)),
        (None, None, Some(v)) => Some(Ok(v)),
        (None, None, None) => None,
    };
    let cells = HeldCells {
        instrument: i,
        exit_term,
        exit,
        exit1,
        exit1_reason,
        stage1: false,
    };
    Ok(Some(HeldCells {
        stage1: cells.exit1 && !cells.exit_true(),
        ..cells
    }))
}

impl DayLoop<'_> {
    /// `error` of day `k` with the day it stopped at, and whether it came from the decision.
    fn tagged(&self, error: PreviewError, k: usize) -> PreviewError {
        // A cancellation is the caller's, not a stop of the day: it carries no day.
        if error.code == "STRATEGY_PREVIEW_CANCELLED" {
            return error;
        }
        error.at(self.days[k], self.decision_phase)
    }

    /// The calendar year in which a trade filled at the open of day `k` settles: two
    /// sessions later (the calendar's, then the weekdays after its end).
    fn settlement_year(&self, k: usize) -> i32 {
        let day = match self.days.get(k + 2) {
            Some(&day) => day,
            None if k + 2 == self.days.len() => self.next_session,
            None => qrp_engine::next_nominal_session(self.next_session),
        };
        day.ymd().0
    }

    /// Day `k` of the Preview (the block's day `day`): the open, the decision at D from the
    /// day's `facts` (or cell by cell when a cell may stop the Preview), the valuation and the
    /// day's records.
    fn day(
        &mut self,
        k: usize,
        day: usize,
        facts: &Day<'_>,
        block: &BlockCells<'_>,
        on_day: &mut dyn FnMut(DayEvent<'_>) -> ControlFlow<()>,
    ) -> Result<(), PreviewError> {
        while let Some(&(from, strategy)) = self.later.get(self.switched)
            && k >= from
        {
            self.switched += 1;
            self.exit_layer = strategy.exit_layer.as_ref();
            self.exit1_layer = strategy.exit1_layer.as_ref();
            self.tracks.tracks = &strategy.tracks;
            self.threshold = strategy.entry_threshold;
        }
        let (ids, session, total) = (self.ids, self.days[k], self.days.len());
        self.decision_phase = false;
        let next_session = self.next_session;
        let settlement_year = if self.engine.withholds() {
            self.settlement_year(k)
        } else {
            0
        };
        let DayLoop {
            engine,
            report,
            decided,
            scaled,
            carried,
            held,
            candidates,
            purchases,
            ranks,
            admitted,
            exit_layer,
            exit1_layer,
            tracks,
            positions,
            positional,
            gate,
            rows_through,
            ..
        } = self;
        let (exit_layer, exit1_layer, tracks) = (*exit_layer, *exit1_layer, *tracks);
        // A session nobody has a row of, with rows after it: the exchange traded nothing that
        // day (known-limits K37), and carried none of the orders accepted before it.
        let market_halted = !facts.totals.irregular
            && !facts.totals.any_member
            && !facts.totals.any_observed
            && session <= *rows_through;
        let quotes = SessionQuotes::new(block.bars, block.factors, session, settlement_year)
            .with_notices(gate, session)
            .with_halt(market_halted);
        // Whether an instrument has a row on the session: from the facts, or on a day decided
        // cell by cell (whose facts may be incomplete), from the rows.
        // A day that submits no BUY reads no Filter, Entry or Selection cell: it is decided
        // cell by cell from the held and pending instruments only.
        let halted = engine.buys_halted(session);
        let by_cell = halted || facts.totals.irregular || CELL_BY_CELL.load(Ordering::Relaxed);
        let observed = |i: Instrument| {
            if by_cell {
                quotes.bar(i).is_some()
            } else {
                facts.observed(i as usize)
            }
        };
        // The day is valued when it is the first or the last, when an instrument is
        // qualified, or when one held or pending before the open has a row.
        let valued = k == 0 || k + 1 == total || facts.totals.any_member || {
            engine.carried_into(carried);
            carried.iter().any(|&i| observed(i))
        };
        let mut day_fills = Vec::new();
        let opening = engine.open(session, &quotes).map_err(engine_error)?;
        // A BUY signal the open neither filled nor kept was released without an order.
        report.decisions.buys.insufficient_cash_at_open += opening.released_buys;
        report.decisions.buys.no_open_price += opening.expired_buys;
        report.decisions.buys.insufficient_volume += opening.volume_released;
        report.decisions.volume_capped += opening.volume_capped;
        report.decisions.limit_day_waits += opening.limit_day_waits;
        for v in &opening.volume_limits {
            let row = VolumeLimitRow {
                order_id: v.order_id,
                instrument_id: ids[v.instrument as usize].to_owned(),
                day: v.session.to_string(),
                quantity_before: v.lots_before * v.unit,
                quantity_filled: v.lots_filled * v.unit,
                session_volume: v.volume,
                unit: v.unit,
                fill_price: v.price,
            };
            report.volume_limits.append(&row).map_err(io_error)?;
        }
        for a in &opening.adjustments {
            let row = AdjustmentRow {
                instrument_id: ids[a.instrument as usize].to_owned(),
                effective_time: Moment::open(a.session).to_string(),
                factor: a.factor,
                quantity_before: a.quantity_before,
                quantity_after: a.quantity_after,
                fraction: a.fraction,
                cash_in_lieu: a.cash_in_lieu,
                tax: a.tax,
            };
            report.adjustments.append(&row).map_err(io_error)?;
            if a.fraction > 0.0 {
                // The cash paid for the fraction is the instrument's trading cash flow, so
                // that its contribution holds it and the cash adjustment stays a rounding
                // residue (quantity-engine.md §5).
                let flow = report.interval.entry(a.instrument).or_insert((0.0, 0.0));
                flow.0 += a.cash_in_lieu;
                // Its tax is a cost of the instrument and one of the taxes paid, as a fill's is.
                flow.1 += a.tax;
                report.taxes_paid += a.tax;
                report.fractional.push(row);
            }
        }
        for s in &opening.settlements {
            report.settlement(s);
        }
        for order in &opening.orders {
            report.order(order, &mut day_fills).map_err(io_error)?;
        }
        engine.close(&quotes).map_err(engine_error)?;

        engine.carried_into(carried);
        for &i in carried.iter() {
            if !observed(i) {
                report.unquoted(i, session, engine.marked(i));
            }
        }
        let qualification = |i: usize| block.qualified[i * block.days + day];
        let member = |i: usize| qualification(i) == QUALIFIED;
        // A session nobody has a row of stops the Preview only when no later day has rows
        // (a day not ingested). With rows after it, the exchange did not trade that day: no
        // instrument is observed, so nothing is decided and nothing fills, as on any day an
        // instrument has no row.
        if !facts.totals.any_member && !facts.totals.any_observed && session > self.rows_through {
            return Err(PreviewError::new(
                "PRIMARY_POPULATION_DAY_MISSING",
                format!("観測市場日 {session} の価格行がありません"),
            ));
        }
        self.decision_phase = true;
        #[cfg(feature = "test-hooks")]
        if !engine.buys_halted(session) && FAIL_DECISION.load(Ordering::Relaxed) == session.0 {
            return Err(PreviewError::new(
                "TEST_INJECTED_DECISION_FAILURE",
                format!("試験のために {session} の判断を止めました"),
            ));
        }
        // A role cell: its value, or why it is unknown. A known value that is not finite
        // breaks the evaluator's contract (it gives NON_FINITE_RESULT instead) and stops.
        let cell =
            |role: Role, file: &RoleBlock, i: usize| -> Result<Result<f64, Reason>, PreviewError> {
                match file.get(i, day) {
                    Ok(v) if v.is_finite() => Ok(Ok(v)),
                    Ok(_) => Err(PreviewError::new(
                        "STRATEGY_DSL_QUANTITY_INPUT_UNAVAILABLE",
                        format!(
                            "{} の {}（観測日 {session}）の値が有限ではありません",
                            role.code(),
                            ids[i],
                        ),
                    )),
                    Err(reason) => Ok(Err(reason)),
                }
            };
        // The day's role cells the decisions could not use (instrument, role, reason).
        let mut unknown: Vec<(Instrument, Role, Reason)> = Vec::new();
        candidates.clear();
        let mut not_qualified = facts.totals.not_qualified;
        // When no cell can stop the Preview, the day's decision row is the facts' row with
        // the lots beyond the cash and the held and pending instruments decided again;
        // otherwise every cell is decided here.
        let purchased = if !by_cell {
            // The float comparison is per unit price of the run's trading unit: an
            // instrument in another unit is compared by its close restated to that unit, and
            // the highest of those stands in for the facts' highest close (over every
            // instrument, which only makes the shortcut rarer).
            let (closes, highest): (&[f64], f64) = if engine.has_units() {
                scaled.clear();
                scaled.extend(
                    facts
                        .closes
                        .iter()
                        .enumerate()
                        .map(|(i, close)| close * engine.unit_scale(i as Instrument)),
                );
                let highest = scaled.iter().fold(f64::NEG_INFINITY, |h, c| {
                    if c.is_nan() { f64::INFINITY } else { h.max(*c) }
                });
                (scaled, highest)
            } else {
                (facts.closes, facts.totals.highest)
            };
            let bounds = (highest != f64::NEG_INFINITY && !engine.clearly_affordable(highest))
                .then(|| engine.affordability_bounds());
            let counts = &mut report.outcomes;
            if decision_row(decided, facts.base, closes, bounds, counts)
                && let Some(bounds) = bounds
            {
                for i in unsure(closes, bounds) {
                    if decided[i] & 0x7F != Outcome::FilterNotMatched as u8
                        && !engine
                            .affordable(i as Instrument, facts.closes[i])
                            .map_err(engine_error)?
                    {
                        counts.change(decided[i], Outcome::InsufficientCurrentCash as u8);
                        decided[i] = Outcome::InsufficientCurrentCash as u8;
                    }
                }
            }
            // The held instruments' decisions that read the position. The facts took such an
            // Exit as false (it is not computed for other instruments): a member whose Exit
            // holds or cannot be computed, or whose first stage sells, is not bought.
            positional.clear();
            let reads_position = positions.is_some();
            for &i in carried.iter().filter(|_| reads_position) {
                if !observed(i) {
                    continue;
                }
                let Some(cells) = held_cells(
                    engine,
                    exit_layer,
                    exit1_layer,
                    tracks,
                    block,
                    positions,
                    i,
                    day,
                    k,
                )?
                else {
                    continue;
                };
                let index = i as usize;
                if member(index) {
                    let before = decided[index];
                    let after = match cells.exit {
                        Some(Err(reason)) if !carried_as_null(reason) => {
                            Outcome::ExitInputUnavailable as u8
                        }
                        _ if before != Outcome::Candidate as u8 => before,
                        _ if cells.exit_true() => Outcome::ExitConditionMatched as u8,
                        _ if cells.stage1 => {
                            Outcome::stage(engine.position(i).map_or(0, |p| p.stage)) as u8
                        }
                        _ => before,
                    };
                    if after != before {
                        counts.change(before, after);
                        decided[index] = after;
                    }
                }
                positional.push(cells);
            }
            // The candidates whose lot the cash buys, ranked in purchase order.
            purchases.fill(0);
            let mut rank = 0;
            for &buy in facts.buys {
                // Without branches: most candidates are refused by the cash check, in no
                // order the predictor learns.
                let i = (buy & !EXIT_KNOWN) as usize;
                let kept = decided[i] == Outcome::Candidate as u8;
                rank += u32::from(kept);
                ranks[i] = rank | buy & EXIT_KNOWN;
                purchases[i / 64] |= u64::from(kept) << (i % 64);
            }
            held.clear();
            let mut read = positional.iter().peekable();
            for &i in carried.iter() {
                let index = i as usize;
                let before = decided[index];
                if !observed(i) {
                    decided[index] = Outcome::PriceRowMissing as u8 | HELD;
                    counts.change(before, decided[index]);
                    continue;
                }
                let cells = read.next_if(|c| c.instrument == i);
                // A held or pending instrument whose Exit is unknown (whatever the reason)
                // has no Exit on the day: the engine keeps it (quantity-engine.md §4.6).
                let exit = match cells.and_then(|c| c.exit) {
                    Some(exit) => exit,
                    None => cell(Role::Exit, block.exit, index)?,
                };
                let exit = match exit {
                    Ok(v) => Some(v != 0.0),
                    Err(reason) => {
                        unknown.push((i, Role::Exit, reason));
                        None
                    }
                };
                if let Some(reason) = cells.and_then(|c| c.exit1_reason) {
                    unknown.push((i, Role::Exit1, reason));
                }
                let exit1 = cells.is_some_and(|c| c.exit1);
                // A delisting notice usable in this decision sells the holding (a pending
                // BUY only is taken back): the Exit that sells it is the Exit's.
                let delisting = gate.usable(index, session.0);
                let outcome = if exit == Some(true) {
                    Outcome::ExitSell as u8
                } else if delisting && engine.holding(i).is_some() {
                    Outcome::DelistingSell as u8
                } else if cells.is_some_and(|c| c.stage1) {
                    Outcome::stage(engine.position(i).map_or(0, |p| p.stage)) as u8
                } else if member(index) {
                    decided[index]
                } else {
                    Outcome::NotQualified as u8
                };
                if facts.base[index] == Outcome::NotQualified as u8
                    && outcome != Outcome::NotQualified as u8
                {
                    not_qualified[usize::from(qualification(index))] -= 1;
                }
                decided[index] = outcome | HELD;
                counts.change(before, decided[index]);
                held.push(Candidate {
                    instrument: i,
                    exit,
                    buy_rank: None,
                    exit1,
                    delisting,
                });
            }
            // The purchases and the held or pending instruments, in instrument order; a
            // held instrument that is bought again keeps its own Exit.
            let mut held = held.iter().peekable();
            for (w, &word) in purchases.iter().enumerate() {
                let mut bits = word;
                while bits != 0 {
                    let i = (w * 64 + bits.trailing_zeros() as usize) as Instrument;
                    bits &= bits - 1;
                    while let Some(h) = held.next_if(|h| h.instrument < i) {
                        candidates.push(*h);
                    }
                    let rank = ranks[i as usize];
                    let (exit, exit1) = match held.next_if(|h| h.instrument == i) {
                        Some(h) => (h.exit, h.exit1),
                        None => ((rank & EXIT_KNOWN != 0).then_some(false), false),
                    };
                    candidates.push(Candidate {
                        instrument: i,
                        exit,
                        buy_rank: Some(rank & !EXIT_KNOWN),
                        exit1,
                        delisting: false,
                    });
                }
            }
            candidates.extend(held);
            // The other cells decided by a value that could not be computed, from the row:
            // a Filter or Entry the day read, and a qualified instrument's Exit (a held
            // one's is recorded above).
            if facts.totals.failed {
                for (index, &byte) in decided.iter().enumerate() {
                    let file = match byte & !HELD {
                        b if b == Outcome::FilterInputUnavailable as u8 => {
                            block.filter.map(|f| (Role::Filter, f))
                        }
                        b if b == Outcome::EntryInputUnavailable as u8 => {
                            Some((Role::Entry, block.entry))
                        }
                        b if b == Outcome::SelectionInputUnavailable as u8 => {
                            block.selection.map(|f| (Role::Selection, f))
                        }
                        b if b == Outcome::ExitInputUnavailable as u8 && byte & HELD == 0 => {
                            Some((Role::Exit, block.exit))
                        }
                        _ => None,
                    };
                    if let Some((role, file)) = file
                        && let Err(reason) = file.get(index, day)
                        && !carried_as_null(reason)
                    {
                        unknown.push((index as Instrument, role, reason));
                    }
                }
                unknown.sort_unstable_by_key(|&(i, role, _)| (i, role as u8));
            }
            u64::from(rank)
        } else {
            admitted.clear();
            decided.fill(0);
            positional.clear();
            for (i, id) in ids.iter().enumerate() {
                let instrument = i as Instrument;
                let is_member = member(i);
                let is_carried = carried.binary_search(&instrument).is_ok();
                let held = if is_carried { HELD } else { 0 };
                if !(is_member || is_carried) {
                    if observed(instrument) {
                        decided[i] = Outcome::NotQualified as u8;
                    }
                    continue;
                }
                let Some(bar) = quotes.bar(instrument) else {
                    decided[i] = Outcome::PriceRowMissing as u8 | held;
                    continue;
                };
                if halted && !is_carried {
                    decided[i] = Outcome::BuysHalted as u8;
                    continue;
                }
                let cells = if is_carried {
                    held_cells(
                        engine,
                        exit_layer,
                        exit1_layer,
                        tracks,
                        block,
                        positions,
                        instrument,
                        day,
                        k,
                    )?
                } else {
                    None
                };
                positional.extend(cells);
                let stage1 = cells.is_some_and(|c| c.stage1);
                let exit = match cells.and_then(|c| c.exit) {
                    Some(exit) => exit,
                    // A value that breaks the evaluator's contract stops a Preview; on a day
                    // that submits no BUY the held instrument's Exit is unknown instead (kept).
                    None => match cell(Role::Exit, block.exit, i) {
                        Err(_) if halted => Err(Reason::NonFiniteResult),
                        other => other?,
                    },
                };
                let exit_reason = exit.err();
                let exit = exit.ok().map(|v| v != 0.0);
                // Why the Filter or Entry the day read is unknown.
                let (mut filter_reason, mut entry_reason) = (None, None);
                let mut selection_reason = None;
                let mut admits = false;
                let mut score = 0.0;
                let outcome = if halted {
                    Outcome::BuysHalted
                } else if !is_member {
                    Outcome::NotQualified
                } else if exit_reason.is_some_and(|r| !carried_as_null(r)) {
                    // An Exit that could not be computed: the instrument is skipped on the
                    // day (user decision 2026-10-22).
                    Outcome::ExitInputUnavailable
                } else if !engine
                    .affordable(instrument, bar.close)
                    .map_err(engine_error)?
                {
                    // The cash is told only of an instrument the Filter lets through (or
                    // cannot judge: that cell is not read, so it stops nothing).
                    match block.filter.map(|file| cell(Role::Filter, file, i)) {
                        Some(Ok(Ok(v))) if v != 1.0 => Outcome::FilterNotMatched,
                        _ => Outcome::InsufficientCurrentCash,
                    }
                } else {
                    let filtered = match block.filter {
                        None => Some(true),
                        Some(file) => match cell(Role::Filter, file, i)? {
                            Ok(v) => Some(v == 1.0),
                            Err(reason) => {
                                filter_reason = Some(reason);
                                None
                            }
                        },
                    };
                    match filtered {
                        None => Outcome::FilterInputUnavailable,
                        Some(false) => Outcome::FilterNotMatched,
                        Some(true) => match cell(Role::Entry, block.entry, i)? {
                            Err(reason) => {
                                entry_reason = Some(reason);
                                Outcome::EntryInputUnavailable
                            }
                            Ok(s) => {
                                if !(0.0..=1.0).contains(&s) {
                                    return Err(PreviewError::new(
                                        "STRATEGY_DSL_QUANTITY_VALUE_INVALID",
                                        format!(
                                            "Entryの値 {s} が0〜1の外です（{id}、観測日 {session}）"
                                        ),
                                    ));
                                }
                                score = s;
                                admits = s >= self.threshold && exit != Some(true) && !stage1;
                                // The Selection is read for an Entry that allows the
                                // purchase, before the ranking and the slots.
                                let selected = match block.selection {
                                    Some(file) if admits => match cell(Role::Selection, file, i)? {
                                        Ok(v) => Some(v == 1.0),
                                        Err(reason) => {
                                            selection_reason = Some(reason);
                                            None
                                        }
                                    },
                                    _ => Some(true),
                                };
                                if selected != Some(true) {
                                    admits = false;
                                    if selected.is_none() {
                                        Outcome::SelectionInputUnavailable
                                    } else {
                                        Outcome::SelectionNotMatched
                                    }
                                } else if admits {
                                    Outcome::Candidate
                                } else if s >= self.threshold {
                                    Outcome::ExitConditionMatched
                                } else {
                                    Outcome::EntryBelowThreshold
                                }
                            }
                        },
                    }
                };
                // A held or pending instrument whose Exit holds is sold, whatever the buy
                // side said (the buy side is still evaluated above, for the same checks as
                // before); so is the first stage of one whose exit1 holds.
                let outcome = if is_carried && exit == Some(true) {
                    Outcome::ExitSell
                } else if is_carried
                    && gate.usable(i, session.0)
                    && engine.holding(instrument).is_some()
                {
                    Outcome::DelistingSell
                } else if stage1 {
                    Outcome::stage(engine.position(instrument).map_or(0, |p| p.stage))
                } else {
                    outcome
                };
                // The cells the decision could not use, in role order: a Filter or Entry
                // that could not be computed, a qualified instrument's Exit that could not
                // be computed, and a held or pending instrument's unknown Exit.
                let failed = |reason: Option<Reason>| reason.filter(|r| !carried_as_null(*r));
                let role = match outcome {
                    Outcome::FilterInputUnavailable => {
                        failed(filter_reason).map(|r| (Role::Filter, r))
                    }
                    Outcome::EntryInputUnavailable => {
                        failed(entry_reason).map(|r| (Role::Entry, r))
                    }
                    Outcome::SelectionInputUnavailable => {
                        failed(selection_reason).map(|r| (Role::Selection, r))
                    }
                    Outcome::ExitInputUnavailable if !is_carried => {
                        failed(exit_reason).map(|r| (Role::Exit, r))
                    }
                    _ => None,
                };
                if let Some((role, reason)) = role {
                    unknown.push((instrument, role, reason));
                }
                if is_carried && let Some(reason) = exit_reason {
                    unknown.push((instrument, Role::Exit, reason));
                }
                if let Some(reason) = cells.and_then(|c| c.exit1_reason) {
                    unknown.push((instrument, Role::Exit1, reason));
                }
                decided[i] = outcome as u8 | held;
                if admits {
                    admitted.push((score, instrument));
                }
                if admits || is_carried {
                    candidates.push(Candidate {
                        instrument,
                        exit,
                        buy_rank: None,
                        exit1: cells.is_some_and(|c| c.exit1),
                        delisting: is_carried && gate.usable(i, session.0),
                    });
                }
            }
            // Purchase order: Entry score descending, ties by instrument code ascending.
            // The keys are distinct (they end with the instrument).
            admitted.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            for (rank, (_, instrument)) in admitted.iter().enumerate() {
                let k = candidates
                    .binary_search_by_key(instrument, |c| c.instrument)
                    .expect("admitted is a candidate");
                candidates[k].buy_rank = Some(rank as u32 + 1);
            }
            not_qualified = [0; QUALIFICATIONS.len()];
            for (i, &byte) in decided.iter().enumerate() {
                if byte & !HELD == Outcome::NotQualified as u8 {
                    not_qualified[usize::from(qualification(i))] += 1;
                }
            }
            report.outcomes.add_row(decided);
            admitted.len() as u64
        };
        // The holding limit keeps the new BUYs up to the free slots, passing over those whose
        // lot at S's close is beyond the even share (Engine::limit_buys); the others are not
        // submitted and say so.
        let dropped = if halted {
            Ok(Vec::new())
        } else if by_cell {
            engine.limit_buys(session, candidates, |i| {
                quotes.bar(i).map_or(f64::NAN, |b| b.close)
            })
        } else {
            // A BUY's close is in the facts (a qualified instrument with a row): read
            // without looking its row up again.
            engine.limit_buys(session, candidates, |i| facts.closes[i as usize])
        }
        .map_err(engine_error)?;
        for &(i, why) in &dropped {
            let index = i as usize;
            let before = decided[index];
            if before & !HELD == Outcome::Candidate as u8 {
                let outcome = match why {
                    Withheld::Slots => Outcome::PositionLimitReached,
                    Withheld::Share => Outcome::AllocationShareInsufficient,
                    Withheld::Cash => Outcome::InsufficientCurrentCash,
                    Withheld::Passed => Outcome::HumanPassed,
                    Withheld::Unasked => Outcome::HumanUnasked,
                };
                let after = outcome as u8 | before & HELD;
                report.outcomes.change(before, after);
                decided[index] = after;
            }
        }
        report.decisions.buys.signals += purchased - dropped.len() as u64;
        // The exit1 holds only for a position whose first stage is still to sell.
        // Without a notice in the run no candidate is a delisting one: the count reads one
        // flag less per candidate.
        let sells = |c: &&Candidate, delisting: bool| {
            (c.exit == Some(true) || c.exit1 || (delisting && c.delisting))
                && engine.holding(c.instrument).is_some()
        };
        report.decisions.sells.signals += if gate.any() {
            candidates.iter().filter(|c| sells(c, true)).count()
        } else {
            candidates.iter().filter(|c| sells(c, false)).count()
        } as u64;
        if report.keeps_cells {
            report.unknown_cells.extend(
                unknown
                    .into_iter()
                    .map(|(i, role, reason)| (i, session, role, reason)),
            );
        }
        // The operand of the Exit that sells a held instrument, from the day's decisions that
        // read the position (in instrument order); asked only for the instruments sold.
        let exit_term = |i: Instrument| {
            positional
                .binary_search_by_key(&i, |c| c.instrument)
                .map_or(0, |k| positional[k].exit_term)
        };
        let resolved = engine
            .decide_with_terms(session, candidates, observed, exit_term)
            .map_err(engine_error)?;
        // The snapshots of the entry BUYs just submitted, taken at this decision.
        if !block.snapshots.is_empty() {
            for c in candidates.iter() {
                if c.buy_rank.is_some()
                    && (engine.holding(c.instrument).is_none() || engine.adds_lots())
                {
                    let lane = c.instrument as usize;
                    let taken = block
                        .snapshots
                        .iter()
                        .map(|cells| match cells.get(lane, day) {
                            Ok(value) => SnapshotCell { value, unknown: 0 },
                            Err(reason) => SnapshotCell {
                                value: f64::NAN,
                                unknown: reason_byte(Some(reason)),
                            },
                        });
                    engine.set_snapshot(session, c.instrument, taken.collect());
                }
            }
        }
        // The orders just submitted are looked up at the next open: their rows of the next
        // session (when the block has it) are asked for now, so that they arrive meanwhile.
        if day + 1 < block.days && k + 1 < total {
            prefetch_rows(block.bars, self.days[k + 1], candidates);
        }
        for order in &resolved {
            report.order(order, &mut day_fills).map_err(io_error)?;
        }
        if k + 1 == total {
            report.open_orders(next_session, engine, &quotes)?;
        }
        if valued {
            report.valuation(session, engine)?;
        }
        if let Some(decisions) = &mut self.decisions {
            decisions.write_all(decided).map_err(io_error)?;
        }
        report.not_qualified(&not_qualified);
        let flow = on_day(DayEvent {
            day_index: k + 1,
            total_days: total,
            observation_time: Moment::open(session).to_string(),
            decision_time: Moment::decision(session).to_string(),
            equity: if valued { report.last.as_ref() } else { None },
            fills: &day_fills,
        });
        if flow.is_break() {
            return Err(cancelled_at(session));
        }
        Ok(())
    }
}

/// Asks for the cache lines of the rows of `session` in `bars` (date and open) of the
/// candidates that submit an order ([`Engine::decide`]): a hint, no effect on any result.
fn prefetch_rows(bars: &Selection<'_>, session: Date, candidates: &[Candidate]) {
    let Some(rows) = bars.on_day(session) else {
        return;
    };
    let columns = BarColumns::new(&bars.segment(rows.segment()));
    for c in candidates {
        if (c.buy_rank.is_some() || c.exit == Some(true) || c.exit1)
            && let Some(k) = rows.likely_row(c.instrument as usize)
        {
            facts::prefetch(&columns.session_dates[k..=k]);
            facts::prefetch(&columns.open[k..=k]);
        }
    }
}
