//! Missing reasons of unknown values (docs/spec/dsl.md §6).

/// Why a value is unknown. The codes are shown on screen and must match exactly.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Reason {
    MissingRow,
    MissingValue,
    IncompleteWindow,
    IncompletePrefix,
    NoEvent,
    NonFiniteResult,
    ZeroDenominator,
    ZeroStandardDeviation,
    DomainError,
    UnknownGroupKey,
    EmptyAverageMembership,
    OutsidePrimaryMembership,
    FilteredOut,
    /// The row a series of a provider was read from is older than the `max_age` the import line
    /// allows (docs/spec/dsl.md §3, `import alt`): a missing-data reason, not `MISSING_ROW`.
    MissingFreshRow,
}

impl Reason {
    /// Every reason, in declaration order.
    pub const ALL: [Reason; 14] = [
        Reason::MissingRow,
        Reason::MissingValue,
        Reason::IncompleteWindow,
        Reason::IncompletePrefix,
        Reason::NoEvent,
        Reason::NonFiniteResult,
        Reason::ZeroDenominator,
        Reason::ZeroStandardDeviation,
        Reason::DomainError,
        Reason::UnknownGroupKey,
        Reason::EmptyAverageMembership,
        Reason::OutsidePrimaryMembership,
        Reason::FilteredOut,
        Reason::MissingFreshRow,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Reason::MissingRow => "MISSING_ROW",
            Reason::MissingValue => "MISSING_VALUE",
            Reason::IncompleteWindow => "INCOMPLETE_WINDOW",
            Reason::IncompletePrefix => "INCOMPLETE_PREFIX",
            Reason::NoEvent => "NO_EVENT",
            Reason::NonFiniteResult => "NON_FINITE_RESULT",
            Reason::ZeroDenominator => "ZERO_DENOMINATOR",
            Reason::ZeroStandardDeviation => "ZERO_STANDARD_DEVIATION",
            Reason::DomainError => "DOMAIN_ERROR",
            Reason::UnknownGroupKey => "UNKNOWN_GROUP_KEY",
            Reason::EmptyAverageMembership => "EMPTY_AVERAGE_MEMBERSHIP",
            Reason::OutsidePrimaryMembership => "OUTSIDE_PRIMARY_MEMBERSHIP",
            Reason::FilteredOut => "FILTERED_OUT",
            Reason::MissingFreshRow => "MISSING_FRESH_ROW",
        }
    }

    /// A reason other than missing data (`MISSING_*`, `INCOMPLETE_*`). Fatal reasons win
    /// over missing-data reasons when operands are combined, and are never excluded from
    /// an aggregation.
    pub fn is_fatal(self) -> bool {
        !matches!(
            self,
            Reason::MissingRow
                | Reason::MissingValue
                | Reason::IncompleteWindow
                | Reason::IncompletePrefix
                | Reason::EmptyAverageMembership
                | Reason::MissingFreshRow
        )
    }
}

/// The reason of an operation from its operands' reasons, in operand order: the first
/// fatal reason, otherwise the first reason.
pub(crate) fn combine(reasons: impl IntoIterator<Item = Option<Reason>> + Clone) -> Option<Reason> {
    reasons
        .clone()
        .into_iter()
        .flatten()
        .find(|r| r.is_fatal())
        .or_else(|| reasons.into_iter().flatten().next())
}

/// [`combine`] of two reasons.
pub(crate) fn combine2(a: Option<Reason>, b: Option<Reason>) -> Option<Reason> {
    match (a, b) {
        (None, None) => None,
        (Some(r), None) | (None, Some(r)) => Some(r),
        (Some(a), Some(b)) => Some(if a.is_fatal() || !b.is_fatal() { a } else { b }),
    }
}
