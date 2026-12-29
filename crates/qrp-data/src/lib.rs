//! QRP Data Plane: ingestion of received J-Quants V2 / 日本銀行 USD/JPY (FXERD04) responses into the
//! normalized relations, atomic publish of views, and zero-copy reads of published views.

mod adjust;
mod boj;
mod cot;
mod date;
pub mod decimal;
mod declared;
mod delisting;
mod disclosures;
mod error;
pub mod export;
mod fins;
pub mod fsys;
mod fx_frame;
mod fx_frames;
mod fx_reference;
mod fx_swap;
mod gate;
mod ingest;
mod investor_types;
mod jp_calendar;
mod jpx;
mod jquants;
mod lot_size;
mod market;
pub mod memory;
mod observed;
pub mod peak_rss;
mod policy_rate;
pub mod profile;
mod relation;
pub mod schedule;
#[cfg_attr(target_arch = "wasm32", path = "sealed_none.rs")]
pub mod sealed;
mod series_declared;
pub mod showcase;
mod source_fields;
mod sources;
mod store;
pub mod synthetic;
pub mod synthetic_world;
pub mod versions;

pub use adjust::CumulativeFactors;
pub use boj::{USDJPY_SERIES, usdjpy as boj_usdjpy};
pub use cot::{
    COT_COLUMNS, COT_HISTORY_KNOWN_AFTER_DAYS, COT_MARKETS, Cot, CotImported, CotKnown,
    CotReleased, CotRow, CotValues,
};
pub use date::Date;
pub use declared::{
    Availability, Declaration, Declared, DeclaredChunk, DeclaredField, DeclaredReceipt,
    DeclaredRow, DeclaredStaged, FieldKind, FieldValue, PeriodKind,
};
pub use disclosures::{DISCLOSURES_FIELDS, DISCLOSURES_RELATION, Intake, disclosures_declaration};
pub use error::{Error, Rejection, Result};
pub use fx_frame::{
    FxBars, FxBarsRef, FxCentre, FxClock, FxFrame, FxTail, fx_bars_kept_bytes, fx_clock,
    fx_local_minute,
};
pub use fx_reference::{FxReference, ReferenceImported, ReferenceRow};
pub use fx_swap::{
    FxSwaps, GMO_FX_PRODUCTS, GmoDay, SwapRow, SwapTold, SwapsAdded, gmo_answer as gmo_swap_answer,
};
pub use gate::{DelistingGate, GateNotice, SupervisionEvent, SupervisionGate};
pub use ingest::{
    COMPACTION_THRESHOLD, CryptoBarsStaged, DailyRecord, FinsAnswers, FinsRebuild, FinsUpgrade,
    FxBarsStaged, Ingest, MarginUpgrade, Publication, Upgrade,
};
pub use investor_types::{
    INVESTOR_TYPES_FIELDS, INVESTOR_TYPES_RELATION, investor_types_declaration,
};
pub use jp_calendar::{is_session as jp_is_session, sessions_until as jp_sessions_until};
pub use jpx::{
    Delisted, Designation, Supervision, delisted as jpx_delisted, supervision as jpx_supervision,
};
pub use jquants::{
    JQUANTS_ENDPOINTS, index_code, instrument_id, jquants_read_fields, short_sale_report_refusal,
};
pub use lot_size::{
    LOT_SIZE_RELATION, LOT_SIZE_ROWS_MAX, LOT_SIZE_SHARES_MAX, LotSize, LotSizesAdded, LotSource,
    add_lot_sizes, bundled_lot_sizes, lot_size_declaration, lot_sizes, lot_sizes_on, lot_units_on,
    parse_lot_sizes,
};
pub use market::Market;
pub use observed::{ObservationIndex, Observed, Reads};
pub use policy_rate::{
    Imported as RatesImported, Known as RatesKnown, PolicyRates, RATE_CURRENCIES, RateRow,
    fx_pair_currencies,
};
pub use relation::{
    ANNOUNCED_DATE, ANNOUNCED_UNKNOWN, Bar, BarColumns, CRYPTO_SYMBOLS, CalendarColumns, Chunk,
    Chunks, ClassificationColumns, CryptoBar, CryptoBarColumns, DelistingColumns, EVENT_CONFIRMING,
    EVENT_RELEASED, EVENT_REVIEWING, FINS_CASH_FLOW_COUNT, FINS_CASH_FLOWS, FINS_COUNT,
    FINS_DISCLOSURE, FINS_NUMBERS, FINS_QUARTERS, FINS_SCHEDULE, FINS_STANDARDS, FINS_STATEMENT,
    FX_FIRST_REGISTERED_CODE, FX_MINUTE_MICROS, FX_PAIRS, FX_REAL_PAIRS, FX_SYNTHETIC_PAIR,
    FX_SYNTHETIC_PLACE, FactorColumns, FinsColumns, FinsRow, FxBar, FxBarColumns, FxColumns,
    FxInstrument, INDEX_BAR_PRICES, IndexBarColumns, MARGIN_ALERT_NUMBERS, MARGIN_ALERT_REASONS,
    MARGIN_NUMBERS, MarginAlertColumns, MarginAlertRow, MarginColumns, MarginRow, NullableF64,
    SHORT_POSITION_PUBLIC_FROM, SHORT_RATIO_VALUES, SOURCE_DELISTED, SOURCE_DELISTED_ARCHIVE,
    SOURCE_SUPERVISION, STATUS_ACTIVE, STATUS_CANCELLED, SUPERVISION_SOURCE_ARCHIVE,
    SUPERVISION_SOURCE_PAGE, ShortPositionColumns, ShortPositionRow, ShortRatioColumns,
    SupervisionColumns, TextColumn, TopixColumns, ValuationColumns, fx_pair_of_input, fx_pip_size,
    short_reporter,
};
pub use series_declared::{
    BuiltinSeries, SeriesSynced, followed as series_followed, read_files as read_series_files,
    read_from_relations as series_read_from_relations, sync as sync_series,
};
pub use source_fields::{AbsentField, EndpointFields, SourceFields};
pub use sources::{Arrival, BUILTIN_SOURCES, BuiltinSource, PROVIDER_FILLED, builtin_source_of};
pub use store::{
    DERIVED_DIR, DailyMarketCoverage, DataPlane, DayRows, MarketDays, RelationCoverage, Relations,
    Selection, View, WINDOW_BYTES, WINDOW_BYTES_PER_CELL, Window, month_windows, window_span,
    with_window_bytes,
};
