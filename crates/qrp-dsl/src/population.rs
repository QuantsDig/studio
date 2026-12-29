//! Population qualification (docs/spec/population.md): whether an instrument can be a
//! candidate on observation day S, decided from S's `classification` row and S's close.
//! Computed per request from the view; nothing is pre-generated.
//!
//! The qualification is split in two (user decision 2026-10-21): the universe (rules 1,
//! 2 and 4–6, Settings-independent) is the population of every expression, Feature and
//! Strategy alike; the buying rules 3 (unit rule period) and 8 (budget) are applied only
//! to the Strategy's candidates ([`candidate_reason`]).

use qrp_data::{
    BarColumns, Chunk, ClassificationColumns, Date, DelistingGate, Selection, View, Window,
    schedule,
};

/// The Settings snapshot of one evaluation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Settings {
    /// [`NO_BUDGET_CAP`] when the budget follows the Strategy's own cash (rule 8 never
    /// excludes: the cash pre-selection at D is the limit).
    pub target_gross_budget_jpy: u64,
    pub minimum_purchasable_lots: u64,
}

/// A `target_gross_budget_jpy` that no price exceeds: the budget follows the cash (the
/// Strategy's virtual remaining budget, docs/spec/population.md rule 8).
pub const NO_BUDGET_CAP: u64 = u64::MAX;

impl Settings {
    /// The same Settings with the budget following the cash when `follows` (a flag of the
    /// saved Settings and of a Paper's copy of them).
    pub fn following_cash(self, follows: bool) -> Settings {
        Settings {
            target_gross_budget_jpy: if follows {
                NO_BUDGET_CAP
            } else {
                self.target_gross_budget_jpy
            },
            ..self
        }
    }
}

/// The unit (lot size) is fixed at 100 shares.
pub const UNIT: u64 = 100;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum QualificationReason {
    ClassificationCoverageUnavailable,
    ClassificationAmbiguous,
    UnitRuleOutsideApplicability,
    UnsupportedClassificationUnitRule,
    ClassificationCodeBindingMismatch,
    PriceCoverageUnavailable,
    PriceUnitContractUnavailable,
    InsufficientGrossBudget,
    Qualified,
    /// A delisting notice is usable in the decision of the day: no new, added or pending
    /// purchase (strategy.md §4.3). Only a Strategy's candidate qualification gives it
    /// ([`candidate_matrix`]); the universe never does. Declared after `Qualified`, in the
    /// order of the qualification byte (`qrp_strategy::area::QUALIFICATIONS`), so that the
    /// byte is the discriminant.
    DelistingAnnounced,
    /// The Strategy's population restriction excludes the instrument on the day: its market
    /// division (population.md rule 4b; [`MarketSet`]), industry (4c; [`SectorSet`]) or size
    /// category (4d; [`ScaleSet`]) is not selected. A universe reason: the instrument is not
    /// in the population of the Strategy's expressions. One reason for the three, so the
    /// persisted qualification byte is unchanged. Declared after `DelistingAnnounced`.
    MarketNotSelected,
    /// The instrument is supervised (監理銘柄) in the decision of the day: no new, added or
    /// pending purchase (population.md rule 10). Only a Strategy's candidate qualification
    /// gives it ([`candidate_matrix`]); the universe never does. Declared after
    /// `MarketNotSelected`: the order of the qualification byte.
    SupervisionDesignated,
    /// The unadjusted close of the day is outside the Strategy's price band
    /// (population.md rule 7b; [`PriceBand`]). A universe reason, like `MarketNotSelected`.
    /// Declared last: the order of the qualification byte.
    PriceOutsideBand,
}

/// The market divisions a Strategy's primary `import` is restricted to (dsl.md §5, `markets`
/// clause): a bit set over the post-reorganization codes 111 (Prime), 112 (Standard) and
/// 113 (Growth). The empty set is no restriction (all instruments, whatever their market
/// code), the same as all three bits: a restriction to all three is normalized to none, so
/// that the canonical text of the unrestricted import is unchanged.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct MarketSet(u8);

impl MarketSet {
    /// The market codes a restriction can name.
    pub const CODES: [u32; 3] = [111, 112, 113];
    /// No restriction.
    pub const ALL: MarketSet = MarketSet(0);

    /// The set of `codes` (each of [`MarketSet::CODES`]); `None` when one is not. All three
    /// codes, or none, is [`MarketSet::ALL`].
    pub fn from_codes(codes: &[u32]) -> Option<MarketSet> {
        let mut bits = 0u8;
        for code in codes {
            bits |= 1 << Self::CODES.iter().position(|c| c == code)?;
        }
        Some(if bits == 0b111 {
            Self::ALL
        } else {
            MarketSet(bits)
        })
    }

    pub fn is_all(self) -> bool {
        self.0 == 0
    }

    /// The codes in ascending order (all three for [`MarketSet::ALL`]).
    pub fn codes(self) -> Vec<u32> {
        Self::CODES
            .iter()
            .enumerate()
            .filter(|(i, _)| self.0 == 0 || self.0 & (1 << i) != 0)
            .map(|(_, c)| *c)
            .collect()
    }

    /// Whether an instrument whose market code is `code` (`None` when unknown) is in the set.
    /// Unrestricted holds for every instrument; a restriction holds only for a known code
    /// in the set.
    pub fn contains(self, code: Option<u32>) -> bool {
        self.0 == 0
            || code
                .and_then(|c| Self::CODES.iter().position(|x| *x == c))
                .is_some_and(|i| self.0 & (1 << i) != 0)
    }

    /// The canonical text of the restriction (`111,112`), `None` for no restriction.
    pub fn text(self) -> Option<String> {
        (self.0 != 0).then(|| {
            self.codes()
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",")
        })
    }
}

/// The bits of `names` (each an entry of `table`) as a set; `None` when one is not in the
/// table. Every entry, or none, is the empty set (no restriction).
fn choice_bits(table: &[&str], names: &[&str]) -> Option<u64> {
    let mut bits = 0u64;
    for name in names {
        bits |= 1 << table.iter().position(|t| t == name)?;
    }
    Some(if bits.count_ones() as usize == table.len() {
        0
    } else {
        bits
    })
}

/// The entries of `table` in `bits` (every entry for the empty set), in table order.
fn choice_names(table: &'static [&'static str], bits: u64) -> Vec<&'static str> {
    table
        .iter()
        .enumerate()
        .filter(|(i, _)| bits == 0 || bits & (1 << i) != 0)
        .map(|(_, t)| *t)
        .collect()
}

/// The 33 industry codes (東証33業種, `classification.sector33_code`) a `sectors` clause can
/// name, in code order. The code of a row that is in none of them (the other, `9999`, or a
/// code the table lacks) is in no restriction's set.
pub(crate) const SECTOR33_CODES: [&str; 33] = [
    "0050", "1050", "2050", "3050", "3100", "3150", "3200", "3250", "3300", "3350", "3400", "3450",
    "3500", "3550", "3600", "3650", "3700", "3750", "3800", "4050", "5050", "5100", "5150", "5200",
    "5250", "6050", "6100", "7050", "7100", "7150", "7200", "8050", "9050",
];

/// The industries a Strategy's primary `import` is restricted to (dsl.md §5, `sectors`
/// clause): a bit set over [`SECTOR33_CODES`]. The empty set is no restriction, the same as
/// all 33 (normalized, as [`MarketSet`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct SectorSet(u64);

impl SectorSet {
    /// No restriction.
    pub const ALL: SectorSet = SectorSet(0);

    /// The set of `codes`; `None` when one is not a 33-industry code.
    pub fn from_codes(codes: &[&str]) -> Option<SectorSet> {
        choice_bits(&SECTOR33_CODES, codes).map(SectorSet)
    }

    pub fn is_all(self) -> bool {
        self.0 == 0
    }

    /// The codes in ascending order (all 33 for [`SectorSet::ALL`]).
    pub fn codes(self) -> Vec<&'static str> {
        choice_names(&SECTOR33_CODES, self.0)
    }

    /// Whether an instrument whose industry code is `code` (`None` when unknown) is in the
    /// set. Unrestricted holds for every instrument; a restriction holds only for a known
    /// code in the set.
    pub fn contains(self, code: Option<&str>) -> bool {
        self.0 == 0
            || code
                .and_then(|c| SECTOR33_CODES.iter().position(|x| *x == c))
                .is_some_and(|i| self.0 & (1 << i) != 0)
    }

    /// The canonical text (`3050,3100`), `None` for no restriction.
    pub fn text(self) -> Option<String> {
        (self.0 != 0).then(|| self.codes().join(","))
    }
}

/// The size categories a `scales` clause can name: the clause's word and the
/// `classification.scale_category` text it stands for, in size order.
pub const SCALE_CATEGORIES: [(&str, &str); 5] = [
    ("core30", "TOPIX Core30"),
    ("large70", "TOPIX Large70"),
    ("mid400", "TOPIX Mid400"),
    ("small1", "TOPIX Small 1"),
    ("small2", "TOPIX Small 2"),
];

const SCALE_WORDS: [&str; 5] = ["core30", "large70", "mid400", "small1", "small2"];

/// The size categories (TOPIXの規模区分) a Strategy's primary `import` is restricted to
/// (dsl.md §5, `scales` clause): a bit set over [`SCALE_CATEGORIES`]. The empty set is no
/// restriction, the same as all five.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct ScaleSet(u64);

impl ScaleSet {
    /// No restriction.
    pub const ALL: ScaleSet = ScaleSet(0);

    /// The set of `words` (each of [`SCALE_CATEGORIES`]'s first); `None` when one is not.
    pub fn from_words(words: &[&str]) -> Option<ScaleSet> {
        choice_bits(&SCALE_WORDS, words).map(ScaleSet)
    }

    pub fn is_all(self) -> bool {
        self.0 == 0
    }

    /// The words in size order (all five for [`ScaleSet::ALL`]).
    pub fn words(self) -> Vec<&'static str> {
        choice_names(&SCALE_WORDS, self.0)
    }

    /// Whether an instrument whose size category text is `category` (`None` when unknown) is
    /// in the set; as [`SectorSet::contains`].
    pub fn contains(self, category: Option<&str>) -> bool {
        self.0 == 0
            || category
                .and_then(|c| SCALE_CATEGORIES.iter().position(|(_, text)| *text == c))
                .is_some_and(|i| self.0 & (1 << i) != 0)
    }

    /// The canonical text (`core30,large70`), `None` for no restriction.
    pub fn text(self) -> Option<String> {
        (self.0 != 0).then(|| self.words().join(","))
    }
}

/// The price band a Strategy's primary `import` is restricted to (dsl.md §5, `price` clause):
/// the unadjusted close of the day, the price traded, is at least `lo` and at most `hi`
/// (both bounds in the band, either side may be open). No bound is no restriction. A band
/// is a universe rule: an instrument outside it on a day is not in the population of the
/// Strategy's expressions that day, so that `rank` and the cross-sectional functions count
/// only the instruments in the band.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct PriceBand {
    /// The bounds as `f64` bits (finite, positive).
    lo: Option<u64>,
    hi: Option<u64>,
}

impl PriceBand {
    /// No restriction.
    pub const NONE: PriceBand = PriceBand { lo: None, hi: None };

    /// The band `lo..=hi` (yen); `None` when a bound is not a positive finite number or
    /// `lo > hi`, or when neither bound is given.
    pub fn new(lo: Option<f64>, hi: Option<f64>) -> Option<PriceBand> {
        let valid = |x: f64| x.is_finite() && x > 0.0;
        if lo.is_some_and(|x| !valid(x)) || hi.is_some_and(|x| !valid(x)) {
            return None;
        }
        if lo.is_none() && hi.is_none() || lo.zip(hi).is_some_and(|(l, h)| l > h) {
            return None;
        }
        Some(PriceBand {
            lo: lo.map(f64::to_bits),
            hi: hi.map(f64::to_bits),
        })
    }

    pub fn is_none(self) -> bool {
        self.lo.is_none() && self.hi.is_none()
    }

    pub fn lo(self) -> Option<f64> {
        self.lo.map(f64::from_bits)
    }

    pub fn hi(self) -> Option<f64> {
        self.hi.map(f64::from_bits)
    }

    /// Whether a price is in the band (inclusive); every price is in no band.
    pub fn contains(self, price: f64) -> bool {
        self.lo().is_none_or(|lo| price >= lo) && self.hi().is_none_or(|hi| price <= hi)
    }

    /// The canonical text (`500..5000`, `500..`, `..5000`), `None` for no restriction.
    pub fn text(self) -> Option<String> {
        (!self.is_none()).then(|| {
            format!(
                "{}..{}",
                self.lo().map_or(String::new(), |x| x.to_string()),
                self.hi().map_or(String::new(), |x| x.to_string())
            )
        })
    }
}

/// The instruments a Strategy names (`codes 1357,1570`; `universe(code_in(1570, 1357))` in a
/// script): the population is these instruments alone, and a named instrument may be a
/// product other than an ordinary domestic stock (an ETF; population.md rule 4). Nothing
/// named is every instrument. At most [`CodeSet::MAX`] codes, held in place so that a
/// [`Restriction`] stays a plain value.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct CodeSet {
    len: u8,
    /// The first `len` are the codes (4 ASCII characters each), ascending and distinct; the
    /// rest are zero.
    codes: [[u8; 4]; CodeSet::MAX],
}

impl Default for CodeSet {
    fn default() -> Self {
        Self::ALL
    }
}

impl CodeSet {
    /// The most codes a Strategy can name.
    pub const MAX: usize = 64;

    /// No instrument named: every instrument.
    pub const ALL: CodeSet = CodeSet {
        len: 0,
        codes: [[0; 4]; CodeSet::MAX],
    };

    /// The set of `codes` (each the 4 characters of an instrument id after `JP_`: digits and
    /// capital letters). `None` for no code, a text that is not a code, or more than
    /// [`CodeSet::MAX`] distinct codes.
    pub fn from_codes(codes: &[&str]) -> Option<CodeSet> {
        let mut all: Vec<[u8; 4]> = Vec::with_capacity(codes.len());
        for code in codes {
            let bytes: [u8; 4] = code.as_bytes().try_into().ok()?;
            if !bytes
                .iter()
                .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
            {
                return None;
            }
            all.push(bytes);
        }
        all.sort_unstable();
        all.dedup();
        if all.is_empty() || all.len() > Self::MAX {
            return None;
        }
        let mut set = Self::ALL;
        set.len = all.len() as u8;
        set.codes[..all.len()].copy_from_slice(&all);
        Some(set)
    }

    pub fn is_all(self) -> bool {
        self.len == 0
    }

    /// The named codes, ascending (none when every instrument is in).
    pub fn codes(&self) -> impl Iterator<Item = &str> {
        self.codes[..usize::from(self.len)]
            .iter()
            .map(|code| std::str::from_utf8(code).expect("codes are ASCII"))
    }

    /// Whether the instrument whose id is `JP_` and `suffix` is named (never when no
    /// instrument is named).
    pub fn names(&self, suffix: Option<&str>) -> bool {
        suffix.is_some_and(|suffix| {
            self.codes[..usize::from(self.len)]
                .binary_search_by(|code| code.as_slice().cmp(suffix.as_bytes()))
                .is_ok()
        })
    }

    /// The canonical clause body (`1357,1570`); `None` when no instrument is named.
    pub fn text(&self) -> Option<String> {
        (!self.is_all()).then(|| self.codes().collect::<Vec<_>>().join(","))
    }
}

/// What a Strategy's primary `import` restricts its population to: the named instruments
/// ([`CodeSet`]), the market divisions ([`MarketSet`]), the industries ([`SectorSet`]), the size
/// categories ([`ScaleSet`]) and the price band ([`PriceBand`]), all of them at once (an AND).
/// None restricted is the whole population, whose canonical text is unchanged.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Restriction {
    pub codes: CodeSet,
    pub markets: MarketSet,
    pub sectors: SectorSet,
    pub scales: ScaleSet,
    pub band: PriceBand,
}

impl Restriction {
    /// No restriction.
    pub const ALL: Restriction = Restriction {
        codes: CodeSet::ALL,
        markets: MarketSet::ALL,
        sectors: SectorSet::ALL,
        scales: ScaleSet::ALL,
        band: PriceBand::NONE,
    };

    pub fn is_all(self) -> bool {
        self == Self::ALL
    }

    /// The canonical clauses, `codes 1357,1570 markets 111,112 sectors 3050 scales core30
    /// price 500..5000` (each only when it restricts, in that order); `None` for no
    /// restriction.
    pub fn text(self) -> Option<String> {
        let clauses: Vec<String> = [
            self.codes.text().map(|codes| format!("codes {codes}")),
            self.markets.text().map(|codes| format!("markets {codes}")),
            self.sectors.text().map(|codes| format!("sectors {codes}")),
            self.scales.text().map(|words| format!("scales {words}")),
            self.band.text().map(|band| format!("price {band}")),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!clauses.is_empty()).then(|| clauses.join(" "))
    }
}

/// The market code of a `classification` row's `market_code` text (`"0111"` is 111).
pub fn parse_market_code(text: &str) -> Option<u32> {
    text.trim().parse().ok()
}

impl QualificationReason {
    pub fn code(self) -> &'static str {
        match self {
            QualificationReason::ClassificationCoverageUnavailable => {
                "CLASSIFICATION_COVERAGE_UNAVAILABLE"
            }
            QualificationReason::ClassificationAmbiguous => "CLASSIFICATION_AMBIGUOUS",
            QualificationReason::UnitRuleOutsideApplicability => "UNIT_RULE_OUTSIDE_APPLICABILITY",
            QualificationReason::UnsupportedClassificationUnitRule => {
                "UNSUPPORTED_CLASSIFICATION_UNIT_RULE"
            }
            QualificationReason::ClassificationCodeBindingMismatch => {
                "CLASSIFICATION_CODE_BINDING_MISMATCH"
            }
            QualificationReason::PriceCoverageUnavailable => "PRICE_COVERAGE_UNAVAILABLE",
            QualificationReason::PriceUnitContractUnavailable => "PRICE_UNIT_CONTRACT_UNAVAILABLE",
            QualificationReason::InsufficientGrossBudget => "INSUFFICIENT_GROSS_BUDGET",
            QualificationReason::DelistingAnnounced => "DELISTING_ANNOUNCED",
            QualificationReason::MarketNotSelected => "MARKET_NOT_SELECTED",
            QualificationReason::SupervisionDesignated => "SUPERVISION_DESIGNATED",
            QualificationReason::PriceOutsideBand => "PRICE_OUTSIDE_BAND",
            QualificationReason::Qualified => "QUALIFIED",
        }
    }

    /// `Some(true)` qualified, `Some(false)` over budget or delisting announced, `None`
    /// unknown (rules 1–7).
    pub fn eligible(self) -> Option<bool> {
        match self {
            QualificationReason::Qualified => Some(true),
            QualificationReason::InsufficientGrossBudget
            | QualificationReason::DelistingAnnounced
            | QualificationReason::MarketNotSelected
            | QualificationReason::PriceOutsideBand
            | QualificationReason::SupervisionDesignated => Some(false),
            _ => None,
        }
    }
}

/// One instrument's decision on day S and the facts it was decided from.
#[derive(Clone, PartialEq, Debug)]
pub struct Qualification {
    pub instrument_id: String,
    pub reason: QualificationReason,
    pub eligible: Option<bool>,
    pub price: Option<f64>,
    pub price_observation: Option<Date>,
    pub code: Option<String>,
    pub product_category: Option<String>,
    pub classification_date: Option<Date>,
    /// `price × 100 × minimum_purchasable_lots` as an exact decimal string.
    pub required_gross_jpy: Option<String>,
    pub unit: Option<u64>,
}

/// The first day the unit rule applies: before it no instrument qualifies
/// (`UNIT_RULE_OUTSIDE_APPLICABILITY`). The rule keeps applying after its stated end
/// (2026-12-31) until a change is known (population.md).
pub fn unit_rule_start() -> Date {
    UNIT_RULE_START
}

/// 2018-10-01 (the day the exchange's trading unit became 100 shares for every stock) as
/// days since 1970-01-01 (checked against `Date::from_ymd` in the tests); a constant so the
/// per-cell rule 3 does not build a date.
const UNIT_RULE_START: Date = Date(17_805);

enum ClassificationAt<'a> {
    None,
    Ambiguous,
    One {
        code: &'a str,
        product_category: Option<&'a str>,
    },
}

struct Decision {
    reason: QualificationReason,
    /// `(price × 100 × lots) × 10^-scale` when the budget rule was reached.
    required: Option<(u128, u32)>,
}

/// Whether a classification row is of an ordinary domestic stock bound to `instrument_id`
/// (rules 4 and 5; population.md §4): what the universe can ever hold of it, whatever the
/// day and the price. ETFs, REITs and other products are not.
pub fn ordinary_stock(instrument_id: &str, code: &str, product_category: Option<&str>) -> bool {
    common_code(code)
        && product_category == Some("011")
        && instrument_id.strip_prefix("JP_") == Some(&code[..4])
}

fn common_code(code: &str) -> bool {
    let b = code.as_bytes();
    b.len() == 5
        && b[..4]
            .iter()
            .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
        && b[4] == b'0'
}

/// The shortest round-trip decimal of `price` as `(digits, scale)`: `price = digits × 10^-scale`.
fn decimal(price: f64) -> Option<(u128, u32)> {
    let text = format!("{price}");
    let (int, frac) = text.split_once('.').unwrap_or((&text, ""));
    let digits: u128 = format!("{int}{frac}").parse().ok()?;
    Some((digits, frac.len() as u32))
}

/// The universe reason (rules 1, 2 and 4–6; population.md §4): whether the instrument is
/// in the population that Feature and Strategy expressions are computed on. It does not
/// depend on the Settings or on the unit rule period. `suffix` is the instrument id after
/// `JP_` (`None` when it does not start with `JP_`). `named` is whether the Strategy names
/// the instrument ([`CodeSet`]): a named instrument need not be an ordinary stock (rule 4).
fn universe_reason(
    suffix: Option<&str>,
    classification: &ClassificationAt<'_>,
    price: Option<f64>,
    named: bool,
) -> QualificationReason {
    let (code, product_category) = match classification {
        ClassificationAt::None => return QualificationReason::ClassificationCoverageUnavailable,
        ClassificationAt::Ambiguous => return QualificationReason::ClassificationAmbiguous,
        ClassificationAt::One {
            code,
            product_category,
        } => (*code, *product_category),
    };
    // The Data Plane holds JPX equities only, so the market condition always holds.
    if !common_code(code) || !(named || product_category == Some("011")) {
        return QualificationReason::UnsupportedClassificationUnitRule;
    }
    if suffix != Some(&code[..4]) {
        return QualificationReason::ClassificationCodeBindingMismatch;
    }
    if !price.is_some_and(|p| p.is_finite() && p > 0.0) {
        return QualificationReason::PriceCoverageUnavailable;
    }
    // Prices are JPY on JPX (data.md), so rule 7 cannot apply.
    QualificationReason::Qualified
}

/// The trading unit (shares per lot) of each instrument of a run, by its place among the
/// run's instruments: [`UNIT`] unless the view's lot sizes (`qrp_data::lot_sizes_on`,
/// docs/spec/data.md §4.25) say another on the run's last day. One unit per instrument
/// holds for the whole run.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Units(Vec<u64>);

impl Units {
    /// Every instrument in the usual unit.
    pub fn usual() -> Units {
        Units(Vec::new())
    }

    /// The units of `ids` (`JP_<code>`) on `day`. Without a lot size of one of them this
    /// is [`Units::usual`], and holds nothing.
    pub fn of(view: &View, ids: &[&str], day: Date) -> Units {
        let sizes = qrp_data::lot_sizes_on(view, day);
        if sizes.is_empty() {
            return Units::usual();
        }
        let size = |id: &str| {
            let code = id.strip_prefix("JP_")?;
            let at = sizes.binary_search_by(|(c, _)| c.as_str().cmp(code)).ok()?;
            Some(sizes[at].1)
        };
        let units: Vec<u64> = ids.iter().map(|id| size(id).unwrap_or(UNIT)).collect();
        if units.iter().all(|unit| *unit == UNIT) {
            return Units::usual();
        }
        Units(units)
    }

    /// The unit of instrument `i`.
    #[inline]
    pub fn get(&self, i: usize) -> u64 {
        self.0.get(i).copied().unwrap_or(UNIT)
    }

    /// Whether every instrument trades in the usual unit.
    pub fn is_usual(&self) -> bool {
        self.0.is_empty()
    }

    /// The instruments in another unit than the usual one, with it.
    pub fn others(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        self.0
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, unit)| *unit != UNIT)
    }
}

/// `price × unit × lots` against the budget in decimal (rule 8): whether it fits, and the
/// required amount as `(digits, scale)` when it could be computed.
fn budget_fits(price: f64, settings: &Settings, unit: u64) -> Option<(bool, Option<(u128, u32)>)> {
    let (digits, scale) = decimal(price)?;
    let factor = u128::from(unit) * u128::from(settings.minimum_purchasable_lots);
    let required = digits.checked_mul(factor);
    let budget = 10u128
        .checked_pow(scale)
        .and_then(|p| p.checked_mul(u128::from(settings.target_gross_budget_jpy)));
    let fits = match (required, budget) {
        (Some(required), Some(budget)) => required <= budget,
        (None, _) => false,
        (_, None) => true,
    };
    Some((fits, required.map(|r| (r, scale))))
}

/// The Strategy's candidate reason on day `day` (population.md §4): the universe reason
/// with the buying rules 3 (unit rule period) and 8 (budget) applied, in the rules' order.
/// `price` is the close of `day` (the one the universe reason was decided from) and `unit`
/// the instrument's trading unit ([`Units`]; [`UNIT`] where the caller counts in the usual
/// unit).
///
/// Rule 8 compares in binary floating point and falls back to the exact decimal only
/// within a relative 1e-9 of the budget, where the two could disagree; elsewhere both give
/// the same answer, so no decimal text is formatted per cell.
pub fn candidate_reason(
    universe: QualificationReason,
    day: Date,
    price: Option<f64>,
    settings: &Settings,
    unit: u64,
) -> QualificationReason {
    match universe {
        QualificationReason::ClassificationCoverageUnavailable
        | QualificationReason::ClassificationAmbiguous => return universe,
        _ if day < UNIT_RULE_START => return QualificationReason::UnitRuleOutsideApplicability,
        QualificationReason::Qualified => {}
        _ => return universe,
    }
    let Some(price) = price else {
        return QualificationReason::PriceCoverageUnavailable;
    };
    let required = price * (unit * settings.minimum_purchasable_lots) as f64;
    let budget = settings.target_gross_budget_jpy as f64;
    // Above 1e30 the decimal digits may not fit the exact comparison; leave it the
    // exact path's answer.
    let fits = if price < 1e30 && (required - budget).abs() > 1e-9 * budget.max(required) {
        required <= budget
    } else {
        match budget_fits(price, settings, unit) {
            Some((fits, _)) => fits,
            None => return QualificationReason::PriceCoverageUnavailable,
        }
    };
    if fits {
        QualificationReason::Qualified
    } else {
        QualificationReason::InsufficientGrossBudget
    }
}

/// One instrument's full decision on one day, with the required amount (for
/// [`qualify_day`]). `settings` is `None` for the universe alone (rules 1, 2, 4–6).
fn decide(
    instrument_id: &str,
    day: Date,
    classification: &ClassificationAt<'_>,
    price: Option<f64>,
    settings: Option<&Settings>,
    unit: u64,
) -> Decision {
    let universe = universe_reason(
        instrument_id.strip_prefix("JP_"),
        classification,
        price,
        false,
    );
    let Some(settings) = settings else {
        return Decision {
            reason: universe,
            required: None,
        };
    };
    let reason = candidate_reason(universe, day, price, settings, unit);
    let required = match reason {
        QualificationReason::Qualified | QualificationReason::InsufficientGrossBudget => price
            .and_then(|p| budget_fits(p, settings, unit))
            .and_then(|(_, r)| r),
        _ => None,
    };
    Decision { reason, required }
}

/// Formats `digits × 10^-scale` with at least one decimal place (the decimal of the
/// price as Python's `str(float)` writes it).
fn decimal_text(digits: u128, scale: u32) -> String {
    let scale = scale as usize;
    if scale == 0 {
        return format!("{digits}.0");
    }
    let text = format!("{digits:0>width$}", width = scale + 1);
    let (int, frac) = text.split_at(text.len() - scale);
    format!("{int}.{frac}")
}

fn classification_on<'a>(
    chunks: impl Iterator<Item = Chunk<'a>>,
    day: i32,
) -> ClassificationAt<'a> {
    let mut found = ClassificationAt::None;
    for chunk in chunks {
        let columns = ClassificationColumns::new(&chunk);
        for (i, &from) in columns.effective_from.iter().enumerate() {
            if from == day {
                found = match found {
                    ClassificationAt::None => ClassificationAt::One {
                        code: columns.code.get(i).unwrap_or_default(),
                        product_category: columns.product_category.get(i),
                    },
                    _ => ClassificationAt::Ambiguous,
                };
            }
        }
    }
    found
}

fn close_on<'a>(mut chunks: impl Iterator<Item = Chunk<'a>>, day: i32) -> Option<f64> {
    chunks.find_map(|chunk| {
        let bars = BarColumns::new(&chunk);
        bars.session_dates
            .binary_search(&day)
            .ok()
            .map(|i| bars.close[i])
    })
}

/// Qualification of every instrument of the view on observation day `day`, in the order
/// of [`View::instrument_ids`]. With `settings` it is the Strategy's candidate
/// qualification (all rules); with `None` it is the universe alone (rules 1, 2, 4–6), the
/// population of Feature and Strategy expressions.
pub fn qualify_day(view: &View, day: Date, settings: Option<&Settings>) -> Vec<Qualification> {
    let ids: Vec<&str> = view.instrument_ids().collect();
    let market = view.daily_market(&ids, day, day);
    let classification = view.classification(&ids, day, day);
    let units = match settings {
        Some(_) => Units::of(view, &ids, day),
        None => Units::usual(),
    };
    ids.iter()
        .enumerate()
        .map(|(i, id)| {
            let class = classification_on(classification.chunks(i), day.0);
            let price = close_on(market.chunks(i), day.0);
            let decision = decide(id, day, &class, price, settings, units.get(i));
            let (code, product_category, classification_date) = match class {
                ClassificationAt::One {
                    code,
                    product_category,
                } => (
                    Some(code.to_owned()),
                    product_category.map(str::to_owned),
                    Some(day),
                ),
                _ => (None, None, None),
            };
            let priced = matches!(
                decision.reason,
                QualificationReason::PriceCoverageUnavailable
                    | QualificationReason::PriceUnitContractUnavailable
                    | QualificationReason::InsufficientGrossBudget
                    | QualificationReason::Qualified
            );
            Qualification {
                instrument_id: (*id).to_owned(),
                reason: decision.reason,
                eligible: decision.reason.eligible(),
                price,
                price_observation: price.map(|_| day),
                code,
                product_category,
                classification_date,
                required_gross_jpy: decision.required.map(|(d, s)| decimal_text(d, s)),
                unit: priced.then_some(units.get(i)),
            }
        })
        .collect()
}

/// The universe reason (rules 1, 2, 4–6) of each instrument on each session:
/// `out[i * sessions.len() + t]` (`Qualified` when in the universe). `market[i]` and
/// `classification[i]` (from the view, for `ids[i]`) must cover the sessions (Date32
/// values, ascending). It does not depend on the Settings; the Strategy applies the buying
/// rules 3 and 8 on top with [`candidate_reason`].
pub fn universe_matrix(
    ids: &[&str],
    sessions: &[i32],
    market: &Selection<'_>,
    classification: &Selection<'_>,
    restriction: Restriction,
) -> Vec<QualificationReason> {
    let days = sessions.len();
    let mut out = vec![QualificationReason::ClassificationCoverageUnavailable; ids.len() * days];
    if out.is_empty() {
        return out;
    }
    // Many instruments: also on the job's free rooms (as many as the scheduler has), each a
    // run of instruments.
    let lanes = if ids.len() >= PARALLEL_INSTRUMENTS {
        schedule::lanes(ids.len() - 1)
    } else {
        Vec::new()
    };
    let part = ids.len().div_ceil(lanes.len() + 1);
    std::thread::scope(|scope| {
        let mut rows = out.chunks_mut(part * days).enumerate();
        let (_, own) = rows.next().expect("at least one instrument");
        for ((k, rows), lane) in rows.zip(lanes) {
            scope.spawn(move || {
                lane.run(|| {
                    universe_rows(
                        ids,
                        k * part,
                        sessions,
                        market,
                        classification,
                        restriction,
                        rows,
                    )
                });
            });
        }
        universe_rows(ids, 0, sessions, market, classification, restriction, own);
    });
    out
}

/// Instruments from which [`universe_matrix`] and [`candidate_matrix`] also use the job's
/// free rooms.
const PARALLEL_INSTRUMENTS: usize = 256;

/// [`universe_matrix`]'s rows of the instruments from `first` on (as many as `out` holds).
/// The unrestricted universe and a restricted one are separate instantiations, so that the
/// unrestricted path does no work for the restriction.
fn universe_rows(
    ids: &[&str],
    first: usize,
    sessions: &[i32],
    market: &Selection<'_>,
    classification: &Selection<'_>,
    restriction: Restriction,
    out: &mut [QualificationReason],
) {
    if restriction.is_all() {
        universe_rows_for::<false>(
            ids,
            first,
            sessions,
            market,
            classification,
            restriction,
            out,
        );
    } else {
        universe_rows_for::<true>(
            ids,
            first,
            sessions,
            market,
            classification,
            restriction,
            out,
        );
    }
}

/// [`universe_rows`] for `RESTRICTED` (`restriction` is not [`Restriction::ALL`]) or not.
fn universe_rows_for<const RESTRICTED: bool>(
    ids: &[&str],
    first: usize,
    sessions: &[i32],
    market: &Selection<'_>,
    classification: &Selection<'_>,
    restriction: Restriction,
    out: &mut [QualificationReason],
) {
    let Restriction {
        codes,
        markets,
        sectors,
        scales,
        band,
    } = restriction;
    let days = sessions.len();
    let mut closes: Vec<Option<f64>> = vec![None; days];
    let mut classes: Vec<ClassAt> = vec![ClassAt::None; days];
    for (k, row) in out.chunks_mut(days).enumerate() {
        let (i, id) = (first + k, ids[first + k]);
        schedule::checkpoint();
        let suffix = id.strip_prefix("JP_");
        // With instruments named, the others are out whatever their rows say (their
        // columns are not read), and a named one may be another product than a stock.
        let named = RESTRICTED && codes.names(suffix);
        if RESTRICTED && !codes.is_all() && !named {
            row.fill(QualificationReason::MarketNotSelected);
            continue;
        }
        closes.fill(None);
        for chunk in market.chunks(i) {
            let (dates, close) = BarColumns::closes(&chunk);
            for_each_session(sessions, dates, |t, row| {
                closes[t] = Some(close[row]);
            });
        }
        classes.fill(ClassAt::None);
        for chunk in classification.chunks(i) {
            let (effective_from, code, product_category, market_code) =
                ClassificationColumns::unit_rule(&chunk);
            let (sector_code, scale_category) = ClassificationColumns::restriction_axes(&chunk);
            // Rows mostly repeat the previous row's texts: decide rules 4–6 once per tuple
            // of dictionary keys (keys are per segment, so the memo is per chunk).
            let mut memo: Option<(DictionaryKeys, ClassAt)> = None;
            for_each_session(sessions, effective_from, |t, row| {
                // The restricted columns are read only for a restriction: the unrestricted
                // universe does the work it did before.
                let restricted = if RESTRICTED {
                    (
                        market_code.key(row),
                        sector_code.key(row),
                        scale_category.key(row),
                    )
                } else {
                    (None, None, None)
                };
                let keys = (
                    code.key(row),
                    product_category.key(row),
                    restricted.0,
                    restricted.1,
                    restricted.2,
                );
                let verdict = match memo {
                    Some((k, verdict)) if k == keys => verdict,
                    _ => {
                        let one = ClassificationAt::One {
                            code: code.get(row).unwrap_or_default(),
                            product_category: product_category.get(row),
                        };
                        let verdict = match universe_reason(suffix, &one, Some(1.0), named) {
                            QualificationReason::Qualified
                                if RESTRICTED
                                    && !(markets.contains(
                                        market_code.get(row).and_then(parse_market_code),
                                    ) && sectors.contains(sector_code.get(row))
                                        && scales.contains(scale_category.get(row))) =>
                            {
                                ClassAt::Fails(QualificationReason::MarketNotSelected)
                            }
                            QualificationReason::Qualified => ClassAt::Fits,
                            reason => ClassAt::Fails(reason),
                        };
                        memo = Some((keys, verdict));
                        verdict
                    }
                };
                classes[t] = match classes[t] {
                    ClassAt::None => verdict,
                    _ => ClassAt::Ambiguous,
                };
            });
        }
        for ((out, class), close) in row.iter_mut().zip(&classes).zip(&closes) {
            *out = match class {
                ClassAt::None => QualificationReason::ClassificationCoverageUnavailable,
                ClassAt::Ambiguous => QualificationReason::ClassificationAmbiguous,
                ClassAt::Fails(reason) => *reason,
                // The rest of `universe_reason` once the classification fits.
                ClassAt::Fits if close.is_some_and(|p| p.is_finite() && p > 0.0) => {
                    QualificationReason::Qualified
                }
                ClassAt::Fits => QualificationReason::PriceCoverageUnavailable,
            };
        }
        // The band is judged on the unadjusted close of the day, once the rules above have
        // qualified it (a separate pass: the loop above is the unrestricted universe's).
        if RESTRICTED && !band.is_none() {
            for (out, close) in row.iter_mut().zip(&closes) {
                if *out == QualificationReason::Qualified
                    && close.is_some_and(|p| !band.contains(p))
                {
                    *out = QualificationReason::PriceOutsideBand;
                }
            }
        }
    }
}

/// The dictionary keys of a classification row's `code`, `product_category`, `market_code`,
/// `sector33_code` and `scale_category`.
type DictionaryKeys = (
    Option<i32>,
    Option<i32>,
    Option<i32>,
    Option<i32>,
    Option<i32>,
);

/// One cell's classification for [`universe_matrix`]: rules 4–6 already decided (they do
/// not depend on the price).
#[derive(Clone, Copy)]
enum ClassAt {
    None,
    Ambiguous,
    Fails(QualificationReason),
    Fits,
}

/// Calls `f(t, row)` for each row whose date is `sessions[t]`. `dates` and `sessions` are
/// ascending, so both are walked once.
fn for_each_session(sessions: &[i32], dates: &[i32], mut f: impl FnMut(usize, usize)) {
    let Some(&first) = dates.first() else {
        return;
    };
    let mut t = sessions.partition_point(|d| *d < first);
    for (row, day) in dates.iter().enumerate() {
        while t < sessions.len() && sessions[t] < *day {
            t += 1;
        }
        if t == sessions.len() {
            break;
        }
        if sessions[t] == *day {
            f(t, row);
        }
    }
}

/// The universe matrix (rules 1, 2, 4–6) of every instrument of a view over a range of
/// sessions (one window of an evaluation), shared by the evaluation's expressions (the
/// Strategy's Filter, Entry and Exit) and the Strategy's candidate mask. Instruments are in
/// the order of [`View::instrument_ids`].
#[derive(Clone, PartialEq)]
pub struct Universe {
    sessions: Vec<i32>,
    instruments: usize,
    reasons: Vec<QualificationReason>,
}

impl std::fmt::Debug for Universe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Universe")
            .field("sessions", &self.sessions.len())
            .field("instruments", &self.instruments)
            .finish()
    }
}

impl Universe {
    /// The universe of the view's instruments `ids` (in the view's order) on `sessions`
    /// (observed market days, ascending), read from one window that holds them.
    pub fn build(
        window: &Window<'_>,
        ids: &[&str],
        sessions: Vec<i32>,
        restriction: Restriction,
    ) -> Universe {
        let (first, last) = match (sessions.first(), sessions.last()) {
            (Some(&first), Some(&last)) => (Date(first), Date(last)),
            _ => window.span(),
        };
        let market = window.daily_market(ids, first, last);
        let classification = window.classification(ids, first, last);
        let reasons = universe_matrix(ids, &sessions, &market, &classification, restriction);
        Universe::from_matrix(sessions, ids.len(), reasons)
    }

    pub(crate) fn from_matrix(
        sessions: Vec<i32>,
        instruments: usize,
        reasons: Vec<QualificationReason>,
    ) -> Universe {
        debug_assert_eq!(reasons.len(), sessions.len() * instruments);
        Universe {
            sessions,
            instruments,
            reasons,
        }
    }

    /// The sessions (Date32, ascending).
    pub fn sessions(&self) -> &[i32] {
        &self.sessions
    }

    pub fn instruments(&self) -> usize {
        self.instruments
    }

    /// Instrument `i`'s reasons on all the sessions.
    pub fn row(&self, i: usize) -> &[QualificationReason] {
        let days = self.sessions.len();
        &self.reasons[i * days..(i + 1) * days]
    }

    /// The index of `sessions[0]` when `sessions` is a contiguous run of this universe's
    /// sessions.
    pub(crate) fn offset_of(&self, sessions: &[i32]) -> Option<usize> {
        let Some(first) = sessions.first() else {
            return Some(0);
        };
        let offset = self.sessions.binary_search(first).ok()?;
        (self.sessions.get(offset..offset + sessions.len()) == Some(sessions)).then_some(offset)
    }
}

/// The Strategy's candidate reason ([`candidate_reason`]: the universe with the buying
/// rules 3 and 8, then the delisting notice of `gate`) of instruments `rows` of `universe`
/// on `sessions`: `out[i * sessions.len() + t]` for `rows[i]`, whose `market[i]` must cover
/// the sessions, `gate`'s instrument `i` is the notices' and `units`' the trading unit. An instrument the rules
/// qualify is `DelistingAnnounced` from the decision day its notice is usable on; one they
/// do not keeps its own reason. `None` when `sessions` is not a contiguous run of the
/// universe's sessions. Many instruments are also split over the job's free rooms, each a
/// run of instruments.
pub fn candidate_matrix(
    universe: &Universe,
    rows: &[usize],
    sessions: &[i32],
    market: &Selection<'_>,
    settings: &Settings,
    units: &Units,
    gate: &DelistingGate,
) -> Option<Vec<QualificationReason>> {
    let offset = universe.offset_of(sessions)?;
    let days = sessions.len();
    let mut out = vec![QualificationReason::Qualified; rows.len() * days];
    if out.is_empty() {
        return Some(out);
    }
    let lanes = if rows.len() >= PARALLEL_INSTRUMENTS {
        schedule::lanes(rows.len() - 1)
    } else {
        Vec::new()
    };
    let part = rows.len().div_ceil(lanes.len() + 1);
    let run = |first: usize, out: &mut [QualificationReason]| {
        candidate_rows(
            universe, rows, first, offset, sessions, market, settings, units, gate, out,
        );
    };
    std::thread::scope(|scope| {
        let mut parts = out.chunks_mut(part * days).enumerate();
        let (_, own) = parts.next().expect("at least one instrument");
        for ((k, out), lane) in parts.zip(lanes) {
            let run = &run;
            scope.spawn(move || lane.run(|| run(k * part, out)));
        }
        run(0, own);
    });
    Some(out)
}

/// [`candidate_matrix`]'s rows of the instruments from `first` on (as many as `out` holds);
/// the universe's sessions from `offset` are `sessions`.
#[allow(clippy::too_many_arguments)]
fn candidate_rows(
    universe: &Universe,
    rows: &[usize],
    first: usize,
    offset: usize,
    sessions: &[i32],
    market: &Selection<'_>,
    settings: &Settings,
    units: &Units,
    gate: &DelistingGate,
    out: &mut [QualificationReason],
) {
    let days = sessions.len();
    let mut closes: Vec<Option<f64>> = vec![None; days];
    for (k, out) in out.chunks_mut(days).enumerate() {
        let i = first + k;
        schedule::checkpoint();
        closes.fill(None);
        for chunk in market.chunks(i) {
            let (dates, close) = BarColumns::closes(&chunk);
            for_each_session(sessions, dates, |t, r| {
                closes[t] = Some(close[r]);
            });
        }
        let reasons = &universe.row(rows[i])[offset..offset + days];
        let unit = units.get(i);
        for (((out, reason), day), close) in out.iter_mut().zip(reasons).zip(sessions).zip(&closes)
        {
            *out = candidate_reason(*reason, Date(*day), *close, settings, unit);
        }
        if gate.has(i) || gate.has_supervision(i) {
            for (out, day) in out.iter_mut().zip(sessions) {
                if *out != QualificationReason::Qualified {
                    continue;
                }
                // A delisting notice first (rule 9), then supervision (rule 10).
                if gate.usable(i, *day) {
                    *out = QualificationReason::DelistingAnnounced;
                } else if gate.supervised(i, *day) {
                    *out = QualificationReason::SupervisionDesignated;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_an_ordinary_stock_bound_to_its_id_can_be_in_the_universe() {
        assert!(ordinary_stock("JP_7203", "72030", Some("011")));
        // An ETF (1489 NEXT FUNDS) is another product category.
        assert!(!ordinary_stock("JP_1489", "14890", Some("012")));
        assert!(!ordinary_stock("JP_1489", "14890", None));
        assert!(!ordinary_stock("JP_7203", "72035", Some("011")));
        assert!(!ordinary_stock("JP_7204", "72030", Some("011")));
    }

    use super::*;

    #[test]
    fn the_unit_rule_starts_when_every_stock_traded_in_100_shares() {
        assert_eq!(Some(unit_rule_start()), Date::from_ymd(2018, 10, 1));
    }

    #[test]
    fn budget_is_compared_in_decimal() {
        assert_eq!(decimal(1234.5), Some((12345, 1)));
        assert_eq!(decimal(0.1 + 0.2), Some((30_000_000_000_000_004, 17)));
        assert_eq!(decimal_text(617_250 * 10, 1), "617250.0");
        assert_eq!(decimal_text(5, 0), "5.0");
        assert_eq!(decimal_text(5, 3), "0.005");
        let settings = Settings {
            target_gross_budget_jpy: 1_000_000,
            minimum_purchasable_lots: 5,
        };
        let one = ClassificationAt::One {
            code: "13010",
            product_category: Some("011"),
        };
        let day = Date::from_ymd(2024, 6, 3).unwrap();
        let at = |price| decide("JP_1301", day, &one, Some(price), Some(&settings), UNIT).reason;
        assert_eq!(at(2000.0), QualificationReason::Qualified);
        // A Feature skips the budget and the unit rule period (rules 3 and 8).
        let feature = |day, price| decide("JP_1301", day, &one, Some(price), None, UNIT).reason;
        assert_eq!(feature(day, 1.0e9), QualificationReason::Qualified);
        let before = Date::from_ymd(2018, 6, 1).unwrap();
        assert_eq!(feature(before, 100.0), QualificationReason::Qualified);
        assert_eq!(
            decide("JP_1301", before, &one, Some(100.0), Some(&settings), UNIT).reason,
            QualificationReason::UnitRuleOutsideApplicability
        );
        assert_eq!(at(2000.1), QualificationReason::InsufficientGrossBudget);
    }

    #[test]
    fn a_budget_that_follows_the_cash_never_excludes_by_price() {
        let fixed = Settings {
            target_gross_budget_jpy: 1_000_000,
            minimum_purchasable_lots: 5,
        };
        assert_eq!(fixed.following_cash(false), fixed);
        let follows = fixed.following_cash(true);
        assert_eq!(follows.target_gross_budget_jpy, NO_BUDGET_CAP);
        assert_eq!(follows.minimum_purchasable_lots, 5);
        let one = ClassificationAt::One {
            code: "13010",
            product_category: Some("011"),
        };
        let day = Date::from_ymd(2024, 6, 3).unwrap();
        let reason = |settings: &Settings, price| {
            decide("JP_1301", day, &one, Some(price), Some(settings), UNIT).reason
        };
        assert_eq!(
            reason(&fixed, 2_500.0),
            QualificationReason::InsufficientGrossBudget
        );
        for price in [2_500.0, 1.0e6, 1.0e12] {
            assert_eq!(reason(&follows, price), QualificationReason::Qualified);
        }
        // The unit rule period still applies.
        let before = Date::from_ymd(2018, 6, 1).unwrap();
        assert_eq!(
            decide("JP_1301", before, &one, Some(100.0), Some(&follows), UNIT).reason,
            QualificationReason::UnitRuleOutsideApplicability
        );
    }

    #[test]
    fn the_candidate_mask_agrees_with_the_decimal_budget() {
        let day = Date::from_ymd(2024, 6, 3).unwrap();
        let q = QualificationReason::Qualified;
        for (budget, lots) in [(1_000_000, 5), (10_000_000, 1), (617_250, 1), (1, 1)] {
            let settings = Settings {
                target_gross_budget_jpy: budget,
                minimum_purchasable_lots: lots,
            };
            let exact = (budget as f64) / (100.0 * lots as f64);
            let mut prices = vec![exact, 0.1 + 0.2, 1234.5, 6172.5, 1.0e29, 2.0e38];
            let mut p = exact;
            for _ in 0..64 {
                p = f64::from_bits(p.to_bits() - 1);
                prices.push(p);
            }
            let mut p = exact;
            for _ in 0..64 {
                p = f64::from_bits(p.to_bits() + 1);
                prices.push(p);
            }
            for price in prices {
                let expected = match budget_fits(price, &settings, UNIT) {
                    None => QualificationReason::PriceCoverageUnavailable,
                    Some((true, _)) => QualificationReason::Qualified,
                    Some((false, _)) => QualificationReason::InsufficientGrossBudget,
                };
                assert_eq!(
                    candidate_reason(q, day, Some(price), &settings, UNIT),
                    expected,
                    "{price} {budget} {lots}"
                );
            }
        }
        // The buying rules keep their place in the order of the rules.
        let settings = Settings {
            target_gross_budget_jpy: 1,
            minimum_purchasable_lots: 1,
        };
        let before = Date::from_ymd(2018, 9, 28).unwrap();
        for (universe, on_day, before_the_rule) in [
            (
                QualificationReason::ClassificationCoverageUnavailable,
                QualificationReason::ClassificationCoverageUnavailable,
                QualificationReason::ClassificationCoverageUnavailable,
            ),
            (
                QualificationReason::UnsupportedClassificationUnitRule,
                QualificationReason::UnsupportedClassificationUnitRule,
                QualificationReason::UnitRuleOutsideApplicability,
            ),
            (
                QualificationReason::PriceCoverageUnavailable,
                QualificationReason::PriceCoverageUnavailable,
                QualificationReason::UnitRuleOutsideApplicability,
            ),
            (
                QualificationReason::Qualified,
                QualificationReason::InsufficientGrossBudget,
                QualificationReason::UnitRuleOutsideApplicability,
            ),
        ] {
            assert_eq!(
                candidate_reason(universe, day, Some(10.0), &settings, UNIT),
                on_day
            );
            assert_eq!(
                candidate_reason(universe, before, Some(10.0), &settings, UNIT),
                before_the_rule
            );
        }
    }

    #[test]
    fn rules_unreachable_through_ingestion_are_still_decided() {
        let settings = Settings {
            target_gross_budget_jpy: 1_000_000,
            minimum_purchasable_lots: 1,
        };
        let day = Date::from_ymd(2024, 6, 3).unwrap();
        let ambiguous = decide(
            "JP_1301",
            day,
            &ClassificationAt::Ambiguous,
            Some(1.0),
            Some(&settings),
            UNIT,
        );
        assert_eq!(
            ambiguous.reason,
            QualificationReason::ClassificationAmbiguous
        );
        let other = ClassificationAt::One {
            code: "72030",
            product_category: Some("011"),
        };
        let mismatch = decide("JP_1301", day, &other, Some(1.0), Some(&settings), UNIT);
        assert_eq!(
            mismatch.reason,
            QualificationReason::ClassificationCodeBindingMismatch
        );
    }
}
