//! Static types: value kinds, units and scopes (docs/spec/dsl.md §4).

use std::fmt;

/// A dimension that a unit is built from. `Ratio` is the empty product; `Int` is separate.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Base {
    AdjustedPrice,
    AdjustedVolume,
    /// Yen per US dollar (the USD/JPY rate).
    JpyPerUsd,
    PercentileRank,
    Price,
    Volume,
    /// The price of a currency pair (the quote currency per one of the base currency), as
    /// the bars of one pair give it.
    FxPrice,
}

impl Base {
    fn name(self) -> &'static str {
        match self {
            Base::AdjustedPrice => "AdjustedPrice<JPY>",
            Base::AdjustedVolume => "AdjustedVolume",
            Base::JpyPerUsd => "JPY/USD",
            Base::PercentileRank => "PercentileRank",
            Base::Price => "Price<JPY>",
            Base::Volume => "Volume",
            Base::FxPrice => "Price<FX>",
        }
    }

    fn is_adjusted(self) -> bool {
        matches!(self, Base::AdjustedPrice | Base::AdjustedVolume)
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Unit {
    Int,
    /// A product of base dimensions with nonzero exponents, sorted by base; empty is `Ratio`.
    Dim(Vec<(Base, i32)>),
}

impl Unit {
    pub fn ratio() -> Unit {
        Unit::Dim(Vec::new())
    }

    pub fn base(base: Base) -> Unit {
        Unit::Dim(vec![(base, 1)])
    }

    pub fn is_ratio(&self) -> bool {
        matches!(self, Unit::Dim(f) if f.is_empty())
    }

    pub fn is_adjusted(&self) -> bool {
        matches!(self, Unit::Dim(f) if f.iter().any(|(b, _)| b.is_adjusted()))
    }

    fn factors(&self) -> &[(Base, i32)] {
        match self {
            Unit::Int => &[],
            Unit::Dim(f) => f,
        }
    }

    /// The unit of a product (`sign` 1) or quotient (`sign` -1). `Int` is dimensionless.
    pub fn combine(&self, other: &Unit, sign: i32) -> Unit {
        let mut out: Vec<(Base, i32)> = self.factors().to_vec();
        for &(base, exponent) in other.factors() {
            match out.iter_mut().find(|(b, _)| *b == base) {
                Some(entry) => entry.1 += sign * exponent,
                None => out.push((base, sign * exponent)),
            }
        }
        out.retain(|(_, e)| *e != 0);
        out.sort();
        Unit::Dim(out)
    }
}

impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unit::Int => write!(f, "Int"),
            Unit::Dim(factors) if factors.is_empty() => write!(f, "Ratio"),
            Unit::Dim(factors) if factors.len() == 1 && factors[0].1 == 1 => {
                write!(f, "{}", factors[0].0.name())
            }
            Unit::Dim(factors) => {
                let parts: Vec<String> = factors
                    .iter()
                    .map(|(b, e)| format!("{}^{e}", b.name()))
                    .collect();
                write!(f, "{}", parts.join("·"))
            }
        }
    }
}

/// What a series is indexed by besides the day.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Scope {
    Instrument,
    Market,
    /// Per group key of the named `sector33` input.
    Group(String),
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Scope::Instrument => write!(f, "Instrument"),
            Scope::Market => write!(f, "Market"),
            Scope::Group(alias) => write!(f, "Group<{alias}>"),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    /// A number with a unit; `Unit::Int` is the `Int` value kind.
    Number(Unit),
    Condition,
    /// A group key (`sector33`).
    Key,
    Timestamp,
    /// The type of an expression that already has a diagnostic.
    Unknown,
}

/// `scope: None` is a scalar (literal or parameter).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Type {
    pub scope: Option<Scope>,
    pub kind: Kind,
}

impl Type {
    pub fn scalar(kind: Kind) -> Type {
        Type { scope: None, kind }
    }

    pub fn unknown() -> Type {
        Type::scalar(Kind::Unknown)
    }

    pub fn unit(&self) -> Option<&Unit> {
        match &self.kind {
            Kind::Number(unit) => Some(unit),
            _ => None,
        }
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self.kind, Kind::Number(_))
    }

    pub fn is_series(&self) -> bool {
        self.scope.is_some()
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = match &self.kind {
            Kind::Number(unit) => unit.to_string(),
            Kind::Condition => "Condition".into(),
            Kind::Key => "GroupKey".into(),
            Kind::Timestamp => "Timestamp".into(),
            Kind::Unknown => "Unknown".into(),
        };
        match &self.scope {
            None => write!(f, "Scalar<{value}>"),
            Some(scope) => write!(f, "Series<{scope},{value}>"),
        }
    }
}
