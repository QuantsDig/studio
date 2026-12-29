//! QRP Strategy (docs/spec/strategy.md): the Strategy definition (shared declarations,
//! Filter / Entry / Exit, entry threshold) checked on top of `qrp-dsl`, and the quantity
//! Preview that evaluates the roles over one Data Plane view, drives `qrp-engine` one day
//! at a time and writes every fact to a per-preview temporary area.

mod area;
mod blocks;
mod bound;
mod day_loop;
mod dead_branch;
mod definition;
mod exit_rule;
mod facts;
pub mod follow;
pub mod fx_script;
mod instrument_view;
mod judge;
mod ledger;
mod ledger_convert;
pub mod live;
mod ndjson;
mod notice;
mod operation;
mod periods;
mod position;
pub mod practice;
pub mod practice_store;
mod preview;
#[cfg(feature = "test-hooks")]
pub mod probe;
pub mod providers;
mod replay;
mod report;
mod run_params;
pub mod script;
pub mod script_reference;
mod store;
mod trading;

pub use area::{
    AdjustmentRow, BuySignals, Contribution, ContributionRow, Counts, DecisionCounts, DecisionRow,
    EquityPoint, FillRow, Filter, HoldingRow, INSTRUMENT_DECISIONS, InstrumentContribution,
    InstrumentTotal, InstrumentTotals, OUTCOME_CODES, OpenHolding, OpenOrder, OrderCounts,
    OrderRow, PAGE_ROWS, Page, PositionView, PreviewArea, ResultSummary, RoleValue, SellReason,
    SellSignals, Summary, TermValue, TradeDate, TradeTotals, UnknownCell, UnquotedCauseTotals,
    UnquotedHolding, UnquotedTotals, UnquotedValuation, UnresolvedRange, VolumeLimitRow,
};
pub use bound::{
    BoundInput, BoundNote, BoundProposal, BoundProposals, BoundShortfall, BoundSide,
    bound_client_id, bound_proposals,
};
pub use day_loop::decide_cell_by_cell;
#[cfg(feature = "test-hooks")]
pub use day_loop::fail_decision_on;
pub use dead_branch::{DeadBranch, DeadKind, DeadRole, Reach};
pub use definition::{
    Checked, Column, Definition, Expansion, OMITTED_SIGNAL_THRESHOLD, Role, RoleDiagnostic,
    Snapshot, Strategy, Threshold, Track, snapshot_type_allowed,
};
pub use exit_rule::{ExitCells, ExitRule, Scratch, cell_of};
pub use facts::carried_as_null;
pub use instrument_view::{
    InstrumentMatch, PRICE_MARGIN_SESSIONS, PricePoint, PriceWindow, SplitPoint, instrument_label,
    instrument_prices, instrument_search, session_volume,
};
pub use judge::{Judgement, judge, judge_with_cash};
pub use ledger::{
    EquityBookPoint, LEDGER_MISMATCHES_LISTED, LedgerDifference, LedgerReport, ShareMismatch,
};
pub use ledger_convert::{LedgerConversions, fill_session, ledger_book_converted};
pub use notice::{
    DegradedNotice, OperationNotice, StopNotice, next_check, operation_notice, operation_notices,
};
pub use operation::{
    AccountKind, Book, ChoiceOutcome, CurrentSettings, DegradedDay, EffectiveBudget,
    LEDGER_HELD_OVER, LEDGER_PASSED, LedgerBook, LedgerChoice, LedgerFill, LedgerKind, LedgerOver,
    LedgerRow, Operation, OperationAccount, OperationDefinition, OperationStore, RunStatus,
    SettingsChange, SettingsRequest, StopRecord, SwitchPlan, VersionRow, advance_operation,
    effective_budget, ledger_book, ledger_choice, ledger_held_over, ledger_over,
};
pub use periods::{DrawdownPeriod, YearRow};
pub use preview::{
    DayEvent, HOLDING_WITH_MAX_POSITIONS, HOLDING_WITH_POSITION_BUDGET, Holding, PreviewError,
    PreviewRequest, PreviewSet, PreviewVersion, PreviewWindow, Progress, WindowRecords, WindowSet,
    WindowValues, check, earliest_from, last_session, preview, preview_gated, preview_halted,
    preview_sets, preview_versions, preview_window_sets, preview_windows, with_pass_state_bytes,
    with_set_loop_bytes,
};
pub use qrp_data::versions::StoreError;
pub use replay::{
    Replay, ReplayDay, ReplayDrop, ReplayTwinDay, Share, Twin, TwinAdjustment, TwinFill,
    TwinSettlement, replay,
};
pub use run_params::{
    AccountRecord, AddBuyRule, FundingKind, ProceedsRule, SettingsRecord, SlotsCopy,
    parameter_values,
};
pub use store::{
    EXIT_SPLIT_FILE, ExitSplitReport, KeyRemoval, REMOVED_MINIMUM_LOTS_FILE, REMOVED_SLOTS_FILE,
    SavedStrategy, StrategyStore, StrategyVersions, UNIVERSE_CLAUSES_FILE, UniverseClausesReport,
    UnreadableVersion,
};
pub use trading::{
    ADVANCE_INTERNAL, Advance, JournalEntry, PanicAt, Restated, Trading, TradingDefinition,
    TradingError, TradingStore, advance, inject_panic,
};
