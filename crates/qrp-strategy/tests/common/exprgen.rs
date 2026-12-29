//! Typed expressions made by a seeded generator, for the tests that run one expression through
//! every way a run is made (`expression_paths.rs`). An expression is a tree (so that a failing
//! one can be cut down to the smallest that still fails) and is rendered as DigScript text.
//!
//! The grammar is the one every role accepts: prices, volumes and counts, compared and
//! joined by `& | !`, with `if`, `clip`, `lag`, `rolling_mean` and the position's fields where
//! the role may read them (`position.*` is not allowed under a time operator).

#![allow(dead_code)]

/// A seeded xorshift generator: the same seed gives the same expressions on every machine.
pub struct Rng(pub u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    pub fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }
}

thread_local! {
    /// The factor of the yen constants of an expression (10.5, 12, 13 and the clip's 11 and 15):
    /// a world whose prices are about 1000 sets it to about 95.
    static PRICE_SCALE: std::cell::Cell<f64> = const { std::cell::Cell::new(1.0) };
}

pub fn set_price_scale(scale: f64) {
    PRICE_SCALE.with(|s| s.set(scale));
}

fn scaled(value: f64) -> String {
    let v = value * PRICE_SCALE.with(std::cell::Cell::get);
    format!("{}", (v * 100.0).round() / 100.0)
}

/// The yen constant `k` of a comparison, as the rendered text reads (a world's scale applied).
pub fn price_constant(k: usize) -> f64 {
    scaled(PRICE_CONSTANTS[k]).parse().unwrap()
}

/// The bounds of `clip`, as the rendered text reads.
pub fn clip_bounds() -> (f64, f64) {
    (scaled(11.0).parse().unwrap(), scaled(15.0).parse().unwrap())
}

/// The volumes a condition compares with.
pub fn volume_constant(k: usize) -> f64 {
    VOLUMES[k].parse().unwrap()
}

pub const CMP: [&str; 5] = [">", "<", ">=", "<=", "=="];
const PRICE_FIELDS: [&str; 4] = [
    "position.entry_price",
    "position.high_since_entry",
    "position.low_since_entry",
    "position.close_high_since_entry",
];
const COUNT_FIELDS: [&str; 3] = ["position.bars_held", "position.lots", "position.stage"];
const PRICE_CONSTANTS: [f64; 3] = [10.5, 12.0, 13.0];

/// A value in yen.
#[derive(Clone, Debug)]
pub enum Price {
    Close,
    Field(usize),
    /// `position.snap.base` / `position.track.top`: what the declarations hold for the position.
    Snapshot,
    Track,
    Add(Box<Price>, Box<Price>),
    Sub(Box<Price>, Box<Price>),
    Times(Box<Price>, &'static str),
    Abs(Box<Price>),
    Max(Box<Price>, Box<Price>),
    Min(Box<Price>, Box<Price>),
    If(Box<Cond>, Box<Price>, Box<Price>),
    Clip(Box<Price>),
    Lag(Box<Price>),
    Mean(Box<Price>),
    /// `rolling_std(x, 3)`: the sample standard deviation of the last 3 values.
    Std(Box<Price>),
    /// `rolling_zscore(x, 3)`: the last of 3 values against their mean, in sample deviations.
    Zscore(Box<Price>),
    /// `rolling_corr(x, y, 3)`: the correlation of the last 3 pairs.
    Corr(Box<Price>, Box<Price>),
    /// `rolling_beta(x, y, 3)`: the regression of x on y over the last 3 pairs.
    Beta(Box<Price>, Box<Price>),
}

#[derive(Clone, Debug)]
pub enum Count {
    Field(usize),
    Constant(usize),
}

/// A condition.
#[derive(Clone, Debug)]
pub enum Cond {
    Prices(Box<Price>, usize, Box<Price>),
    PriceAgainst(Box<Price>, usize, usize),
    Volume(usize, usize),
    VolumeAgainstLag(usize),
    Counts(Count, usize, Count),
    Or(Box<Cond>, Box<Cond>),
    And(Box<Cond>, Box<Cond>),
    Not(Box<Cond>),
    Known(Box<Price>),
    /// A condition on the day's order of the instruments (`rank`).
    Rank(usize, usize),
}

const VOLUMES: [&str; 3] = ["1000", "2000", "2500"];

impl Price {
    pub fn render(&self) -> String {
        match self {
            Price::Close => "s.close".into(),
            Price::Field(k) => PRICE_FIELDS[*k].into(),
            Price::Snapshot => "position.snap.base".into(),
            Price::Track => "position.track.top".into(),
            Price::Add(a, b) => format!("({} + {})", a.render(), b.render()),
            Price::Sub(a, b) => format!("({} - {})", a.render(), b.render()),
            Price::Times(a, k) => format!("({} * {k})", a.render()),
            Price::Abs(a) => format!("abs({})", a.render()),
            Price::Max(a, b) => format!("max({}, {})", a.render(), b.render()),
            Price::Min(a, b) => format!("min({}, {})", a.render(), b.render()),
            Price::If(c, a, b) => format!("if({}, {}, {})", c.render(), a.render(), b.render()),
            Price::Clip(a) => format!("clip({}, {}, {})", a.render(), scaled(11.0), scaled(15.0)),
            Price::Lag(a) => format!("lag({}, 1)", a.render()),
            Price::Mean(a) => format!("rolling_mean({}, 2)", a.render()),
            Price::Std(a) => format!("rolling_std({}, 3)", a.render()),
            Price::Zscore(a) => format!("rolling_zscore({}, 3)", a.render()),
            Price::Corr(a, b) => format!("rolling_corr({}, {}, 3)", a.render(), b.render()),
            Price::Beta(a, b) => format!("rolling_beta({}, {}, 3)", a.render(), b.render()),
        }
    }

    /// Smaller trees of the same kind: each child alone, and each child cut down.
    pub fn smaller(&self) -> Vec<Price> {
        let mut out = vec![Price::Close];
        match self {
            Price::Close | Price::Field(_) | Price::Snapshot | Price::Track => out.clear(),
            Price::Add(a, b)
            | Price::Sub(a, b)
            | Price::Max(a, b)
            | Price::Min(a, b)
            | Price::Corr(a, b)
            | Price::Beta(a, b) => {
                out.extend([(**a).clone(), (**b).clone()]);
                out.extend(a.smaller().into_iter().map(|a| self.with_first(a)));
                out.extend(b.smaller().into_iter().map(|b| self.with_second(b)));
            }
            Price::Times(a, _)
            | Price::Abs(a)
            | Price::Clip(a)
            | Price::Lag(a)
            | Price::Mean(a)
            | Price::Std(a)
            | Price::Zscore(a) => {
                out.push((**a).clone());
                out.extend(a.smaller().into_iter().map(|a| self.with_first(a)));
            }
            Price::If(c, a, b) => {
                out.extend([(**a).clone(), (**b).clone()]);
                out.extend(
                    c.smaller()
                        .into_iter()
                        .map(|c| Price::If(Box::new(c), a.clone(), b.clone())),
                );
            }
        }
        out
    }

    fn with_first(&self, a: Price) -> Price {
        let a = Box::new(a);
        match self {
            Price::Add(_, b) => Price::Add(a, b.clone()),
            Price::Sub(_, b) => Price::Sub(a, b.clone()),
            Price::Max(_, b) => Price::Max(a, b.clone()),
            Price::Min(_, b) => Price::Min(a, b.clone()),
            Price::Times(_, k) => Price::Times(a, k),
            Price::Abs(_) => Price::Abs(a),
            Price::Clip(_) => Price::Clip(a),
            Price::Lag(_) => Price::Lag(a),
            Price::Mean(_) => Price::Mean(a),
            Price::Std(_) => Price::Std(a),
            Price::Zscore(_) => Price::Zscore(a),
            Price::Corr(_, b) => Price::Corr(a, b.clone()),
            Price::Beta(_, b) => Price::Beta(a, b.clone()),
            other => other.clone(),
        }
    }

    fn with_second(&self, b: Price) -> Price {
        let b = Box::new(b);
        match self {
            Price::Add(a, _) => Price::Add(a.clone(), b),
            Price::Sub(a, _) => Price::Sub(a.clone(), b),
            Price::Max(a, _) => Price::Max(a.clone(), b),
            Price::Min(a, _) => Price::Min(a.clone(), b),
            Price::Corr(a, _) => Price::Corr(a.clone(), b),
            Price::Beta(a, _) => Price::Beta(a.clone(), b),
            other => other.clone(),
        }
    }
}

impl Count {
    pub fn render(&self) -> String {
        match self {
            Count::Field(k) => COUNT_FIELDS[*k].into(),
            Count::Constant(k) => k.to_string(),
        }
    }
}

impl Cond {
    pub fn render(&self) -> String {
        match self {
            Cond::Prices(a, op, b) => format!("({} {} {})", a.render(), CMP[*op], b.render()),
            Cond::PriceAgainst(a, op, k) => {
                format!(
                    "({} {} {})",
                    a.render(),
                    CMP[*op],
                    scaled(PRICE_CONSTANTS[*k])
                )
            }
            Cond::Volume(op, k) => format!("(s.volume {} {})", CMP[*op], VOLUMES[*k]),
            Cond::VolumeAgainstLag(op) => format!("(s.volume {} lag(s.volume, 1))", CMP[*op]),
            Cond::Counts(a, op, b) => format!("({} {} {})", a.render(), CMP[*op], b.render()),
            Cond::Or(a, b) => format!("({} | {})", a.render(), b.render()),
            Cond::And(a, b) => format!("({} & {})", a.render(), b.render()),
            Cond::Not(a) => format!("!({})", a.render()),
            Cond::Known(a) => format!("is_known({})", a.render()),
            Cond::Rank(op, k) => {
                format!("(rank(s.close) {} {})", CMP[*op], ["0.3", "0.5", "0.8"][*k])
            }
        }
    }

    /// Smaller conditions: a child alone, a child cut down, a comparison of the close alone.
    pub fn smaller(&self) -> Vec<Cond> {
        let leaf = Cond::PriceAgainst(Box::new(Price::Close), 0, 1);
        let mut out = vec![leaf];
        match self {
            Cond::Or(a, b) | Cond::And(a, b) => {
                out.extend([(**a).clone(), (**b).clone()]);
                out.extend(
                    a.smaller()
                        .into_iter()
                        .map(|a| self.rebuilt(a, (**b).clone())),
                );
                out.extend(
                    b.smaller()
                        .into_iter()
                        .map(|b| self.rebuilt((**a).clone(), b)),
                );
            }
            Cond::Not(a) => {
                out.push((**a).clone());
                out.extend(a.smaller().into_iter().map(|a| Cond::Not(Box::new(a))));
            }
            Cond::Prices(a, op, b) => {
                out.extend(
                    a.smaller()
                        .into_iter()
                        .map(|a| Cond::Prices(Box::new(a), *op, b.clone())),
                );
                out.extend(
                    b.smaller()
                        .into_iter()
                        .map(|b| Cond::Prices(a.clone(), *op, Box::new(b))),
                );
            }
            Cond::PriceAgainst(a, op, k) => {
                out.extend(
                    a.smaller()
                        .into_iter()
                        .map(|a| Cond::PriceAgainst(Box::new(a), *op, *k)),
                );
            }
            Cond::Known(a) => {
                out.extend(a.smaller().into_iter().map(|a| Cond::Known(Box::new(a))));
            }
            _ => {}
        }
        out
    }

    fn rebuilt(&self, a: Cond, b: Cond) -> Cond {
        match self {
            Cond::Or(..) => Cond::Or(Box::new(a), Box::new(b)),
            _ => Cond::And(Box::new(a), Box::new(b)),
        }
    }

    /// Whether the text reads a field of the position.
    pub fn reads_position(&self) -> bool {
        self.render().contains("position.")
    }
}

/// What a generated expression may read.
#[derive(Clone, Copy)]
pub struct Reads {
    /// `position.*` fields (the held roles).
    pub position: bool,
    /// `position.snap.base` is declared.
    pub snapshot: bool,
    /// `position.track.top` is declared.
    pub track: bool,
}

pub fn price(r: &mut Rng, depth: usize, reads: Reads) -> Price {
    if depth == 0 || r.chance(4) {
        if reads.position && r.chance(3) {
            return Price::Field(r.below(PRICE_FIELDS.len()));
        }
        if reads.snapshot && r.chance(3) {
            return Price::Snapshot;
        }
        if reads.track && r.chance(3) {
            return Price::Track;
        }
        return Price::Close;
    }
    let d = depth - 1;
    let no_position = Reads {
        position: false,
        snapshot: false,
        track: false,
    };
    let boxed = |p: Price| Box::new(p);
    match r.below(14) {
        0 => Price::Add(boxed(price(r, d, reads)), boxed(price(r, d, reads))),
        1 => Price::Sub(boxed(price(r, d, reads)), boxed(price(r, d, reads))),
        2 => Price::Times(
            boxed(price(r, d, reads)),
            ["0.9", "1.1", "2", "0"][r.below(4)],
        ),
        3 => Price::Abs(boxed(price(r, d, reads))),
        4 => Price::Max(boxed(price(r, d, reads)), boxed(price(r, d, reads))),
        5 => Price::Min(boxed(price(r, d, reads)), boxed(price(r, d, reads))),
        6 => Price::If(
            Box::new(cond(r, d, reads)),
            boxed(price(r, d, reads)),
            boxed(price(r, d, reads)),
        ),
        7 => Price::Clip(boxed(price(r, d, reads))),
        8 => Price::Lag(boxed(price(r, d, no_position))),
        9 => Price::Std(boxed(price(r, d, no_position))),
        11 => Price::Zscore(boxed(price(r, d, no_position))),
        12 => Price::Corr(
            boxed(price(r, d, no_position)),
            boxed(price(r, d, no_position)),
        ),
        13 => Price::Beta(
            boxed(price(r, d, no_position)),
            boxed(price(r, d, no_position)),
        ),
        _ => Price::Mean(boxed(price(r, d, no_position))),
    }
}

fn count(r: &mut Rng, reads: Reads) -> Count {
    if reads.position && r.chance(2) {
        Count::Field(r.below(COUNT_FIELDS.len()))
    } else {
        Count::Constant(r.below(4))
    }
}

pub fn cond(r: &mut Rng, depth: usize, reads: Reads) -> Cond {
    if depth == 0 {
        return Cond::PriceAgainst(Box::new(Price::Close), r.below(5), r.below(3));
    }
    let d = depth - 1;
    let boxed = |c: Cond| Box::new(c);
    match r.below(13) {
        0 | 1 => Cond::Prices(
            Box::new(price(r, d, reads)),
            r.below(5),
            Box::new(price(r, d, reads)),
        ),
        2 => Cond::PriceAgainst(Box::new(price(r, d, reads)), r.below(5), r.below(3)),
        3 => Cond::Volume(r.below(5), r.below(3)),
        4 if reads.position => Cond::Counts(
            Count::Field(r.below(COUNT_FIELDS.len())),
            r.below(5),
            count(r, reads),
        ),
        4 => Cond::Volume(r.below(5), r.below(3)),
        5 | 6 => Cond::Or(boxed(cond(r, d, reads)), boxed(cond(r, d, reads))),
        7 | 8 => Cond::And(boxed(cond(r, d, reads)), boxed(cond(r, d, reads))),
        9 => Cond::Not(boxed(cond(r, d, reads))),
        10 => Cond::Known(Box::new(price(r, d, reads))),
        11 => Cond::Rank(r.below(5), r.below(3)),
        _ => Cond::VolumeAgainstLag(r.below(5)),
    }
}

/// The text of a DigScript line for the Entry (a 0..1 score), by number.
pub const ENTRIES: [&str; 5] = [
    "rank(s.volume)",
    "digital_score(s.volume, 0, 5000)",
    "digital_score(s.volume, 0, 2500)",
    "linear_score(s.close, 8, 14)",
    "digital_score(s.close, 9, 12)",
];
