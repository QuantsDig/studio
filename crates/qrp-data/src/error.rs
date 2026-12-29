use std::io;

use arrow_schema::ArrowError;

/// A provider response rejected by validation. Each variant is a fixed error code.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rejection {
    JquantsInvalidResponse,
    JquantsInvalidInstrumentCode,
    JquantsInvalidPrice,
    JquantsInvalidVolume,
    JquantsInvalidTurnover,
    JquantsInvalidMarketCap,
    JquantsInvalidAdjustmentFactor,
    JquantsDailyNotAvailable,
    JquantsCalendarInvalid,
    JquantsCalendarPartial,
    JquantsInvalidFinancials,
    BojInvalidResponse,
    JpxInvalidPage,
    FxUnknownPair,
    FxInvalidBar,
    FxInstrumentConflict,
    FxInstrumentInvalid,
    CryptoUnknownSymbol,
    CryptoInvalidBar,
    /// A provider's declaration of a dataset that cannot name a relation and its columns
    /// (docs/spec/data.md §4.23).
    DeclaredInvalidDeclaration,
    /// A declaration that changes what the stored rows of its relation mean: only fields
    /// added at the end keep the schema version.
    DeclaredSchemaChanged,
    /// A row that is not of its declaration (the fields, their types, the period).
    DeclaredInvalidRow,
    /// The declaration asks for sealed files and the Data Plane's sealing is off.
    DeclaredSealingOff,
    /// Two different disclosures of one issuer would stand at one `period` of the disclosures' relation.
    DisclosureKeyCollision,
}

impl Rejection {
    pub fn code(self) -> &'static str {
        match self {
            Rejection::JquantsInvalidResponse => "JQUANTS_INVALID_RESPONSE",
            Rejection::JquantsInvalidInstrumentCode => "JQUANTS_INVALID_INSTRUMENT_CODE",
            Rejection::JquantsInvalidPrice => "JQUANTS_INVALID_PRICE",
            Rejection::JquantsInvalidVolume => "JQUANTS_INVALID_VOLUME",
            Rejection::JquantsInvalidTurnover => "JQUANTS_INVALID_TURNOVER",
            Rejection::JquantsInvalidMarketCap => "JQUANTS_INVALID_MARKET_CAP",
            Rejection::JquantsInvalidAdjustmentFactor => "JQUANTS_INVALID_ADJUSTMENT_FACTOR",
            Rejection::JquantsDailyNotAvailable => "JQUANTS_DAILY_NOT_AVAILABLE",
            Rejection::JquantsCalendarInvalid => "JQUANTS_CALENDAR_INVALID",
            Rejection::JquantsCalendarPartial => "JQUANTS_CALENDAR_PARTIAL",
            Rejection::JquantsInvalidFinancials => "JQUANTS_INVALID_FINANCIALS",
            Rejection::BojInvalidResponse => "BOJ_INVALID_RESPONSE",
            Rejection::JpxInvalidPage => "JPX_INVALID_PAGE",
            Rejection::FxUnknownPair => "FX_UNKNOWN_PAIR",
            Rejection::FxInvalidBar => "FX_INVALID_BAR",
            Rejection::FxInstrumentConflict => "FX_INSTRUMENT_CONFLICT",
            Rejection::FxInstrumentInvalid => "FX_INSTRUMENT_INVALID",
            Rejection::CryptoUnknownSymbol => "CRYPTO_UNKNOWN_SYMBOL",
            Rejection::CryptoInvalidBar => "CRYPTO_INVALID_BAR",
            Rejection::DeclaredInvalidDeclaration => "DECLARED_INVALID_DECLARATION",
            Rejection::DeclaredSchemaChanged => "DECLARED_SCHEMA_CHANGED",
            Rejection::DeclaredInvalidRow => "DECLARED_INVALID_ROW",
            Rejection::DeclaredSealingOff => "SEALING_OFF",
            Rejection::DisclosureKeyCollision => "DISCLOSURE_KEY_COLLISION",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", .0.code())]
    Rejected(Rejection),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Arrow(#[from] ArrowError),
    #[error("data plane is inconsistent: {0}")]
    Corrupt(String),
    /// The published view was written by an older layout (format) of the Data Plane.
    #[error("DATA_PLANE_FORMAT_OUTDATED")]
    Outdated,
    /// The Data Plane's sealed files need a key that this machine's key store does not hold
    /// (a data root copied from another machine or user), or the process has no key store.
    #[error("DATA_KEY_MISSING")]
    KeyMissing,
    /// A sealed file does not open with the key of its Data Plane.
    #[error("DATA_KEY_MISMATCH")]
    KeyMismatch,
}

impl From<Rejection> for Error {
    fn from(rejection: Rejection) -> Self {
        Error::Rejected(rejection)
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
