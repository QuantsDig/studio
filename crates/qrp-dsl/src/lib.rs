//! QRP DSL: parser, type / unit checker, canonical form and digest, and the evaluator that
//! computes expressions over a `qrp-data` view (docs/spec/dsl.md, feature.md, population.md).

// No unsafe code in the computation (docs/spec/verification.md §1.1).
#![forbid(unsafe_code)]

mod canonical;
mod chart;
mod check;
mod data_series;
pub mod derived;
mod diagnostic;
mod eval;
pub mod expand;
mod functions;
mod levels;
mod population;
mod reason;
pub mod state;
mod syntax;
mod types;

pub use chart::{CHART_INDICATORS, ChartLine, chart_lines};
pub use check::{
    BarProgram, EQUITY_BAR_FIELDS, FX_BAR_FIELDS, FieldClass, FxFieldClass, PositionField,
    PositionTypes, Program, Reads,
};
pub use data_series::data_series_of;
pub use diagnostic::{Diagnostic, Span, brief_of_fields};
pub use eval::{
    AltKeys, BarColumn, Carried, Cell, ChunkOutput, ChunkSink, CrossForm, CrossStats,
    EmaCrossStats, EvalError, Evaluation, FrameBars, JpDays, LaneOutput, PackedColumn, PackedSet,
    Pointwise, Request, Root, STATE_CELL_BYTES, STORED_CELLS, SwingPoint, Swings, Targets,
    WindowOutput, alt_keys, alt_late_days, alt_stale_days, bars_read_back, cross_stats,
    earliest_from, ema_stats, evaluate, evaluate_bars, evaluate_frames, evaluate_frames_carried,
    evaluate_frames_from, evaluate_frames_from_packed, evaluate_frames_window,
    evaluate_frames_window_packed, evaluate_many, evaluate_many_unordered,
    evaluate_many_unordered_alone, evaluate_many_unordered_in_blocks, give_back, lane_states,
    lanes_alone, plan_nodes, pointwise_cell, random, reads_from_start, reset_cross_stats,
    reset_ema_stats, running_sums, same_outputs, use_ema_cross, use_integer_cross,
    warmup_observations, with_bars_origin, with_buffers_kept, with_running_sums, without_chains,
};
pub use functions::{Function, Param};
pub use levels::{BandLine, PriceLevel};
pub use population::{
    CodeSet, MarketSet, NO_BUDGET_CAP, PriceBand, Qualification, QualificationReason, Restriction,
    SCALE_CATEGORIES, ScaleSet, SectorSet, Settings, UNIT, Units, Universe, candidate_matrix,
    candidate_reason, ordinary_stock, qualify_day, unit_rule_start, universe_matrix,
};
pub use reason::Reason;
pub use syntax::{
    AltSource, Ast, BinaryOp, Decl, HINDSIGHT_PREFIX, Interface, Literal, MAX_AST_DEPTH,
    MAX_GROUP_NESTING, MaxAge, Mode, Node, NodeId, NodeKind, POSITION, ParamDecl, ParamKind,
    ParamValue, RESERVED_ALIASES, SNAPSHOT, Source, TRACK, UnaryOp, WHEN, alt_imports,
    declared_restriction, import_kinds, input_restriction, normalize_inputs, shut_import_kinds,
};
pub use types::{Base, Kind, Scope, Type, Unit};
