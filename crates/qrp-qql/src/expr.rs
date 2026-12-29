//! The small expression languages of a search besides the DSL: the row expressions that
//! `agg` takes (arithmetic over the named columns), the aggregations, the `group_by` keys
//! and the `measure` columns; and the substitution of `let` names into DSL text.

use std::collections::{BTreeMap, BTreeSet};

use crate::QqlError;
use crate::benchmark::Benchmark;

/// A measure column: a value that is known only after the decision day.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Measure {
    /// `fwd_return(h)`: the adjusted close `h` sessions after the day over the adjusted open
    /// of the next session, minus 1.
    FwdReturn(usize),
    /// `fwd_open_return(h)`: the adjusted open `h + 1` sessions after the day over the adjusted
    /// open of the next session, minus 1 (`h` is 1 for the open of the next session to the open
    /// after it: what a position bought at the next open earns until the open `h` sessions
    /// later, with no close in it).
    FwdOpenReturn(usize),
    /// `fwd_excess(h)`: `fwd_return(h)` minus its equal-weight mean over the day's
    /// universe (the instruments of the universe whose `fwd_return(h)` is known).
    FwdExcess(usize),
    /// `fwd_max_return(h, k)`: the highest adjusted high of sessions `k + 1..=h` over the
    /// adjusted open of the next session, minus 1 (how far the row went up at best after
    /// the first `k` sessions; `k` is 0 when not written).
    FwdMax(usize, usize),
    /// `fwd_days_to_max(h)`: the session (1..=h) of the highest adjusted high of the next `h`
    /// sessions, the first when it repeats; known when `fwd_max_return(h)` is.
    FwdDaysToMax(usize),
    /// `fwd_min_return(h)`: the lowest adjusted low of the next `h` sessions over the
    /// adjusted open of the next session, minus 1 (the worst unrealised loss of a position
    /// bought at that open; 0 or below when the open is the lowest).
    FwdMin(usize),
    /// `fwd_min_vs_close(h)`: the lowest adjusted low of the next `h` sessions over the
    /// decision day's adjusted close, minus 1 (whether the row went below the close the
    /// signal was seen at, and by how much).
    FwdMinClose(usize),
    /// `open_gap()`: the next session's adjusted open over the decision day's adjusted
    /// close, minus 1 (what the signal's close price misses at the open the order fills at).
    OpenGap,
    /// `mkt_return(h)`, `mkt_capw_return(h)`, `budget_return(h)`, `budget_capw_return(h)`:
    /// the benchmark's return from the next session's open to the close `h` sessions later
    /// ([`crate::benchmark`]; where `fwd_return(h)` starts); the same for every row of the day.
    Benchmark(Benchmark, usize),
    /// `exit_return(<exit>)`: the return of a position bought at the next session's open
    /// and sold by the query's exit `k` ([`crate::exit`]), which sells by session `h`.
    Exit(usize, usize),
    /// `exit_state(<exit>)`: why `exit_return` of the same exit is known or not, as a code
    /// ([`crate::exit::exit_states`]).
    ExitState(usize, usize),
    /// `exit_peak(<exit>)` / `exit_trough(<exit>)`: the highest high / the lowest low of
    /// the position of `exit_return` over its fill price, minus 1, until its sale.
    ExitPeak(usize, usize),
    ExitTrough(usize, usize),
    /// `delisting_days()`: the sessions after the decision day up to the instrument's
    /// delisting day (1: it delists on the next session); unknown when it has no notice, no
    /// delisting day or the day is not after the decision day or beyond the observed sessions.
    DelistingDays,
    /// `delisting_calendar_days()`: the same in calendar days.
    DelistingCalendarDays,
    /// `delisted_within(h)`: 1 when the delisting day is in the next `h` sessions, 0 when
    /// not and the JPX list was fetched after them (so a delisting would be on it), else
    /// unknown.
    DelistedWithin(usize),
    /// `delisting_reason()`: the reason of the delisting as a code, an index of the result's
    /// `delisting_reasons` (unknown without a notice that gives one).
    DelistingReason,
    /// `announced_before()`: 1 when the decision day is on or after the day the delisting
    /// was decided, 0 when before; unknown when the decision day is not known.
    AnnouncedBefore,
}

impl Measure {
    /// Whether it reads `delisting_notices`.
    pub fn reads_delisting(&self) -> bool {
        matches!(
            self,
            Measure::DelistingDays
                | Measure::DelistingCalendarDays
                | Measure::DelistedWithin(_)
                | Measure::DelistingReason
                | Measure::AnnouncedBefore
        )
    }

    pub fn horizon(self) -> usize {
        match self {
            Measure::FwdOpenReturn(h) => h + 1,
            Measure::FwdReturn(h)
            | Measure::FwdExcess(h)
            | Measure::FwdMax(h, _)
            | Measure::FwdDaysToMax(h)
            | Measure::FwdMin(h)
            | Measure::FwdMinClose(h)
            | Measure::Benchmark(_, h)
            | Measure::Exit(_, h)
            | Measure::ExitState(_, h)
            | Measure::ExitPeak(_, h)
            | Measure::ExitTrough(_, h) => h,
            Measure::DelistedWithin(h) => h,
            Measure::OpenGap => 1,
            Measure::DelistingDays
            | Measure::DelistingCalendarDays
            | Measure::DelistingReason
            | Measure::AnnouncedBefore => 0,
        }
    }
}

/// The functions that read values after the decision day: only `measure` may call them.
pub const MEASURE_FUNCTIONS: [&str; 21] = [
    "fwd_return",
    "fwd_open_return",
    "fwd_excess",
    "fwd_max_return",
    "fwd_days_to_max",
    "fwd_min_return",
    "fwd_min_vs_close",
    "open_gap",
    "mkt_return",
    "mkt_capw_return",
    "budget_return",
    "budget_capw_return",
    "exit_return",
    "exit_state",
    "exit_peak",
    "exit_trough",
    "delisting_days",
    "delisting_calendar_days",
    "delisted_within",
    "delisting_reason",
    "announced_before",
];

/// The measures without an argument.
const NO_ARGUMENT: [&str; 5] = [
    "open_gap",
    "delisting_days",
    "delisting_calendar_days",
    "delisting_reason",
    "announced_before",
];

/// The measures of an exit's position (named by the exit, not a horizon).
const EXIT_MEASURES: [&str; 4] = ["exit_return", "exit_state", "exit_peak", "exit_trough"];

/// The longest horizon of a measure, in sessions.
pub const MAX_HORIZON: usize = 250;

#[derive(Clone, PartialEq, Debug)]
pub enum Token {
    Ident(String),
    Number(f64),
    /// One of `( ) , + - * / & | !`.
    Punct(char),
    /// A comparison: `<`, `<=`, `>`, `>=`, `==` or `!=`.
    Compare(Cmp),
}

/// The names of the aggregations an `agg` entry may be (`having` reads their values by the names
/// the entries were given; it does not calculate them).
const AGG_FUNCTIONS: [&str; 20] = [
    "count",
    "days",
    "known",
    "mean",
    "win",
    "median",
    "quantile",
    "std",
    "sum",
    "sumsq",
    "min",
    "max",
    "daily_mean",
    "daily_excess",
    "rank_corr",
    "t_nonoverlap",
    "matched",
    "matched_sd",
    "matched_quantile",
    "pool",
];

/// Tokens of a row expression, an aggregation or a group key.
pub fn tokenize(text: &str, what: &str) -> Result<Vec<Token>, QqlError> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            tokens.push(Token::Ident(chars[start..i].iter().collect()));
        } else if c.is_ascii_digit() || c == '.' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_digit()
                    || chars[i] == '.'
                    || chars[i] == 'e'
                    || chars[i] == 'E'
                    || ((chars[i] == '-' || chars[i] == '+') && matches!(chars[i - 1], 'e' | 'E')))
            {
                i += 1;
            }
            let literal: String = chars[start..i].iter().collect();
            let value: f64 = literal.parse().map_err(|_| {
                QqlError::new(
                    "QQL_INVALID_EXPRESSION",
                    format!("{what}: 数値 `{literal}` を読めません"),
                )
            })?;
            if !value.is_finite() {
                return Err(QqlError::new(
                    "QQL_INVALID_EXPRESSION",
                    format!("{what}: 数値 `{literal}` は有限ではありません"),
                ));
            }
            tokens.push(Token::Number(value));
        } else if "(),+-*/&|".contains(c) || c == '!' && chars.get(i + 1) != Some(&'=') {
            tokens.push(Token::Punct(c));
            i += 1;
        } else if "<>=!".contains(c) {
            let equals = chars.get(i + 1) == Some(&'=');
            let cmp = match (c, equals) {
                ('<', false) => Cmp::Lt,
                ('<', true) => Cmp::Le,
                ('>', false) => Cmp::Gt,
                ('>', true) => Cmp::Ge,
                ('=', true) => Cmp::Eq,
                ('!', true) => Cmp::Ne,
                _ => {
                    return Err(QqlError::new(
                        "QQL_INVALID_EXPRESSION",
                        format!("{what}: `{c}` は使えません（比較は < <= > >= == !=）"),
                    ));
                }
            };
            tokens.push(Token::Compare(cmp));
            i += 1 + usize::from(equals);
        } else {
            return Err(QqlError::new(
                "QQL_INVALID_EXPRESSION",
                format!("{what}: `{c}` は使えません"),
            ));
        }
    }
    Ok(tokens)
}

/// A comparison of two row values.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

/// An expression over the columns of a row: numbers, column names, `+ - * /`, unary `-`,
/// parentheses, the comparisons `< <= > >= == !=`, `&`, `|`, `!` and `if(c, x)` (as in the
/// DSL, plus `if`). A value that is not finite is unknown. A condition is 1 (true), 0
/// (false) or unknown; as a condition, a value is true when it is known and not 0. `&`, `|`
/// and `!` follow the three-valued logic of the DSL (false `&` unknown is false, true `|`
/// unknown is true); a comparison with an unknown side is unknown. `if(c, x)` is `x` where
/// `c` is true, unknown otherwise.
#[derive(Clone, PartialEq, Debug)]
pub enum RowExpr {
    Number(f64),
    Column(usize),
    Neg(Box<RowExpr>),
    Binary(char, Box<RowExpr>, Box<RowExpr>),
    /// A condition or `if` (one variant, so that the arithmetic stays as tight as it was).
    Condition(Box<Condition>),
}

/// The conditions of a [`RowExpr`].
#[derive(Clone, PartialEq, Debug)]
pub enum Condition {
    Compare(Cmp, RowExpr, RowExpr),
    And(RowExpr, RowExpr),
    Or(RowExpr, RowExpr),
    Not(RowExpr),
    If(RowExpr, RowExpr),
}

/// A value as a condition: `Some(true)` when known and not 0, `None` when unknown.
fn truth(v: f64) -> Option<bool> {
    v.is_finite().then_some(v != 0.0)
}

/// A condition as a value: 1, 0 or unknown (NaN).
fn value(c: Option<bool>) -> f64 {
    match c {
        Some(true) => 1.0,
        Some(false) => 0.0,
        None => f64::NAN,
    }
}

impl RowExpr {
    /// The value over one row; `column(c)` is column `c`'s value (NaN when unknown).
    pub fn eval(&self, column: &impl Fn(usize) -> f64) -> f64 {
        match self {
            RowExpr::Number(v) => *v,
            RowExpr::Column(c) => column(*c),
            RowExpr::Neg(x) => -x.eval(column),
            RowExpr::Binary(op, a, b) => {
                let (a, b) = (a.eval(column), b.eval(column));
                let v = match op {
                    '+' => a + b,
                    '-' => a - b,
                    '*' => a * b,
                    _ => a / b,
                };
                if v.is_finite() { v } else { f64::NAN }
            }
            RowExpr::Condition(c) => c.eval(column),
        }
    }

    pub fn columns(&self, out: &mut BTreeSet<usize>) {
        match self {
            RowExpr::Number(_) => {}
            RowExpr::Column(c) => {
                out.insert(*c);
            }
            RowExpr::Neg(x) => x.columns(out),
            RowExpr::Binary(_, a, b) => {
                a.columns(out);
                b.columns(out);
            }
            RowExpr::Condition(c) => match &**c {
                Condition::Not(x) => x.columns(out),
                Condition::Compare(_, a, b)
                | Condition::And(a, b)
                | Condition::Or(a, b)
                | Condition::If(a, b) => {
                    a.columns(out);
                    b.columns(out);
                }
            },
        }
    }
}

impl Condition {
    #[inline(never)]
    fn eval(&self, column: &impl Fn(usize) -> f64) -> f64 {
        match self {
            Condition::Compare(cmp, a, b) => {
                let (a, b) = (a.eval(column), b.eval(column));
                if !(a.is_finite() && b.is_finite()) {
                    return f64::NAN;
                }
                value(Some(match cmp {
                    Cmp::Lt => a < b,
                    Cmp::Le => a <= b,
                    Cmp::Gt => a > b,
                    Cmp::Ge => a >= b,
                    Cmp::Eq => a == b,
                    Cmp::Ne => a != b,
                }))
            }
            Condition::And(a, b) => match (truth(a.eval(column)), truth(b.eval(column))) {
                (Some(false), _) | (_, Some(false)) => 0.0,
                (Some(true), Some(true)) => 1.0,
                _ => f64::NAN,
            },
            Condition::Or(a, b) => match (truth(a.eval(column)), truth(b.eval(column))) {
                (Some(true), _) | (_, Some(true)) => 1.0,
                (Some(false), Some(false)) => 0.0,
                _ => f64::NAN,
            },
            Condition::Not(x) => value(truth(x.eval(column)).map(|t| !t)),
            Condition::If(c, x) => match truth(c.eval(column)) {
                Some(true) => x.eval(column),
                _ => f64::NAN,
            },
        }
    }
}

/// An aggregation that is computed day by day and then averaged over the days.
#[derive(Clone, PartialEq, Debug)]
pub enum Daily {
    /// `daily_mean(x)`: the mean of the day's rows.
    Mean(RowExpr),
    /// `rank_corr(x, y)`: the day's Spearman correlation (Pearson of the average ranks) of
    /// the rows where both are known.
    RankCorr(RowExpr, RowExpr),
    /// `daily_excess(x)`: the mean of the day's rows less the mean of the day's pool
    /// (`sample_matched.pool`), unknown unless both are known.
    Excess(RowExpr),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Agg {
    Count,
    /// The number of sessions with at least one row.
    Days,
    Mean(RowExpr),
    /// `win(x)`: the share of the known values that are above 0.
    Win(RowExpr),
    /// `known(x)`: the number of rows where `x` is known.
    Known(RowExpr),
    Median(RowExpr),
    Quantile(RowExpr, f64),
    Std(RowExpr),
    /// `sum(x)` and `sumsq(x)`: the sum and the sum of squares of the known values (the
    /// sufficient statistics, so that groups of days can be put together afterwards).
    Sum(RowExpr),
    SumSq(RowExpr),
    Min(RowExpr),
    Max(RowExpr),
    /// The mean over the days of a daily value.
    Daily(Daily),
    /// `t_nonoverlap(daily, h)`: the t of the daily value on every `h`-th day of the
    /// group, averaged over the `h` offsets.
    TNonoverlap(Daily, usize),
    /// `matched(a)`, `matched_sd(a)`, `matched_quantile(a, p)`: aggregation `a` over the
    /// rows drawn at random by `sample_matched` (per day, as many rows of the pool as the
    /// group has), once per seed, then the mean, standard deviation or quantile over the
    /// seeds.
    Matched(Box<Agg>, Spread),
    /// `pool(a)`: aggregation `a` over every row of the day's pool (`sample_matched.pool`)
    /// on the days of the group (no draw: what `matched` estimates).
    Pool(Box<Agg>),
}

/// How [`Agg::Matched`] sums up its seeds.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Spread {
    Mean,
    /// The sample standard deviation (ddof=1).
    Sd,
    Quantile(f64),
}

impl Daily {
    /// The columns the daily value reads.
    pub fn columns(&self, out: &mut BTreeSet<usize>) {
        match self {
            Daily::Mean(x) | Daily::Excess(x) => x.columns(out),
            Daily::RankCorr(x, y) => {
                x.columns(out);
                y.columns(out);
            }
        }
    }
}

impl Agg {
    /// The columns the aggregation reads.
    pub fn columns(&self, out: &mut BTreeSet<usize>) {
        match self {
            Agg::Count | Agg::Days => {}
            Agg::Mean(x)
            | Agg::Win(x)
            | Agg::Known(x)
            | Agg::Median(x)
            | Agg::Quantile(x, _)
            | Agg::Std(x)
            | Agg::Sum(x)
            | Agg::SumSq(x)
            | Agg::Min(x)
            | Agg::Max(x) => x.columns(out),
            Agg::Daily(d) | Agg::TNonoverlap(d, _) => d.columns(out),
            Agg::Matched(a, _) | Agg::Pool(a) => a.columns(out),
        }
    }

    /// The `t_nonoverlap` the aggregation is (or holds in a `matched` or `pool`): the daily
    /// value and the spacing `h` of the days it takes.
    pub fn t_nonoverlap(&self) -> Option<(&Daily, usize)> {
        match self {
            Agg::TNonoverlap(daily, h) => Some((daily, *h)),
            Agg::Matched(a, _) | Agg::Pool(a) => a.t_nonoverlap(),
            _ => None,
        }
    }

    /// Whether the aggregation reads the rows drawn by `sample_matched`.
    pub fn matched(&self) -> bool {
        matches!(self, Agg::Matched(..))
    }

    /// Whether the aggregation reads the day's pool (`pool`, `daily_excess`).
    pub fn pooled(&self) -> bool {
        matches!(
            self,
            Agg::Pool(_) | Agg::Daily(Daily::Excess(_)) | Agg::TNonoverlap(Daily::Excess(_), _)
        )
    }

    /// Whether the aggregation reads `sample_matched` (its draws or its pool).
    pub fn sampled(&self) -> bool {
        self.matched() || self.pooled()
    }
}

/// A `group_by` key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GroupKey {
    Year,
    Month,
    Date,
    Code,
    /// `weekday(date)`: the decision day's weekday, Monday 1 … Friday 5.
    Weekday,
    /// `segment(n)`: the number of the `n`-session block of the calendar the decision day
    /// is in, counted from the calendar's first session (so it does not depend on the period).
    Segment(usize),
    /// `part(YYYY-MM-DD)`: 0 for the decision days before the date (the learning part),
    /// 1 for those on or after it (the evaluation part); the value is the date's day number.
    Part(i32),
    /// `weekday(fill_date)`: the weekday of the next observed market day, the one the
    /// decision fills on; unknown after the calendar's last day.
    FillWeekday,
    /// `regime(condition)`: the DSL condition's value (true / false / unknown); the root is
    /// the index into the search's DSL roots.
    Regime(usize),
    /// `bucket(x, k)`: 1..=k by the day's average rank of the DSL value among the rows
    /// where it is known; unknown otherwise. With `full` (`bucket(x, k, full)`), a day with
    /// fewer than k rows puts its known rows under key 0 instead.
    Bucket(usize, usize, bool),
    /// `sector(g)`: the 33-sector code of the `sector33` input `g` (an index into the
    /// evaluation's keys, [`qrp_dsl::Evaluation::keys`]); unknown when the row has none.
    Sector(usize),
    /// `key(x)`: the value of the DSL number `x` itself when it is an integer (any other
    /// value, and an unknown one, is the null group); an index into the search's DSL roots.
    Key(usize),
    /// `stratum(i)` (`i` is 1 or 2, stored as 0 or 1): the value of the `i`th key of
    /// `sample_matched.by` for the row, so that the real rows and the drawn ones of a
    /// stratum share a group.
    Stratum(usize),
}

/// A column by name: its index and whether it holds a condition (1, 0 or unknown; a let
/// whose DSL value is a Condition).
pub type Columns<'a> = dyn Fn(&str) -> Option<(usize, bool)> + 'a;

/// An unknown-column error with the columns the query has: the writer of a query sees what
/// the name can be without reading the query again. Other errors pass as they are.
pub fn naming_columns<'n>(error: QqlError, names: impl IntoIterator<Item = &'n str>) -> QqlError {
    if error.code != "QQL_INVALID_EXPRESSION" || !error.message.ends_with("` はありません") {
        return error;
    }
    let names: Vec<&str> = names.into_iter().collect();
    let listed = if names.is_empty() {
        "この問い合わせに列はありません。let か measure に書きます".to_owned()
    } else {
        format!("この問い合わせの列: {}", names.join(", "))
    };
    QqlError::new(error.code, format!("{}（{listed}）", error.message))
}

struct Parser<'a> {
    tokens: &'a [Token],
    at: usize,
    what: &'a str,
    /// The columns read so far that hold a condition.
    conditions: Vec<usize>,
    /// Parsing a table's `having`: a name followed by `(` that is an aggregation's is told how to
    /// write it (as an `agg` entry, read here by its name).
    having: bool,
}

impl<'a> Parser<'a> {
    fn new(tokens: &'a [Token], what: &'a str) -> Parser<'a> {
        Parser {
            tokens,
            at: 0,
            what,
            conditions: Vec::new(),
            having: false,
        }
    }

    /// The text between the parentheses that follow (the next token is the `(`), for an example in
    /// a refusal: `r` of `max(r)`. `…` where it does not close.
    fn call_text(&self) -> String {
        let (mut depth, mut text) = (0usize, String::new());
        for token in &self.tokens[self.at..] {
            match token {
                Token::Punct('(') => {
                    depth += 1;
                    if depth > 1 {
                        text.push('(');
                    }
                }
                Token::Punct(')') => {
                    depth -= 1;
                    if depth == 0 {
                        return text;
                    }
                    text.push(')');
                }
                Token::Punct(',') => text.push_str(", "),
                Token::Punct(c) => text.push(*c),
                Token::Ident(name) => text.push_str(name),
                Token::Number(v) => text.push_str(&format!("{v}")),
                Token::Compare(op) => text.push_str(match op {
                    Cmp::Lt => " < ",
                    Cmp::Le => " <= ",
                    Cmp::Gt => " > ",
                    Cmp::Ge => " >= ",
                    Cmp::Eq => " == ",
                    Cmp::Ne => " != ",
                }),
            }
        }
        "…".to_owned()
    }

    fn error(&self, message: impl Into<String>) -> QqlError {
        QqlError::new(
            "QQL_INVALID_EXPRESSION",
            format!("{}: {}", self.what, message.into()),
        )
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    /// Whether `expr` is a condition (as in the DSL: a comparison, `& | !` or a condition
    /// column; `if(c, x)` and a condition times a number are numbers).
    fn is_condition(&self, expr: &RowExpr) -> bool {
        match expr {
            RowExpr::Column(c) => self.conditions.contains(c),
            RowExpr::Condition(c) => !matches!(**c, Condition::If(..)),
            RowExpr::Number(_) | RowExpr::Neg(_) | RowExpr::Binary(..) => false,
        }
    }

    /// `expr` as the operand of `op`: a condition when `condition`, else a number.
    fn want(&self, expr: &RowExpr, condition: bool, op: &str) -> Result<(), QqlError> {
        if self.is_condition(expr) == condition {
            return Ok(());
        }
        let (want, found) = if condition {
            ("条件（比較か & | !）", "数値")
        } else {
            ("数値", "条件")
        };
        Err(QqlError::new(
            "QQL_TYPE_MISMATCH",
            format!(
                "{}: `{op}` には{want}が必要です（{found}の式があります）",
                self.what
            ),
        ))
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(&Token::Punct(c)) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: char) -> Result<(), QqlError> {
        if self.eat(c) {
            Ok(())
        } else {
            Err(self.error(format!("`{c}` が必要です")))
        }
    }

    fn end(&self) -> Result<(), QqlError> {
        match self.peek() {
            None => Ok(()),
            Some(_) => Err(self.error("式の後に余分な字句があります")),
        }
    }

    fn ident(&mut self) -> Result<String, QqlError> {
        match self.peek() {
            Some(Token::Ident(name)) => {
                let name = name.clone();
                self.at += 1;
                Ok(name)
            }
            _ => Err(self.error("名前が必要です")),
        }
    }

    fn integer(&mut self) -> Result<usize, QqlError> {
        match self.peek() {
            Some(Token::Number(v)) if v.fract() == 0.0 && *v >= 1.0 && *v <= 1e9 => {
                let v = *v as usize;
                self.at += 1;
                Ok(v)
            }
            _ => Err(self.error("1以上の整数が必要です")),
        }
    }

    fn number(&mut self) -> Result<f64, QqlError> {
        match self.peek() {
            Some(Token::Number(v)) => {
                let v = *v;
                self.at += 1;
                Ok(v)
            }
            _ => Err(self.error("数値が必要です")),
        }
    }

    /// `expr := conj ("|" conj)*`.
    fn row(&mut self, columns: &Columns<'_>) -> Result<RowExpr, QqlError> {
        let mut left = self.conj(columns)?;
        while self.eat('|') {
            let right = self.conj(columns)?;
            self.want(&left, true, "|")?;
            self.want(&right, true, "|")?;
            left = RowExpr::Condition(Box::new(Condition::Or(left, right)));
        }
        Ok(left)
    }

    /// `conj := cmp ("&" cmp)*`.
    fn conj(&mut self, columns: &Columns<'_>) -> Result<RowExpr, QqlError> {
        let mut left = self.cmp(columns)?;
        while self.eat('&') {
            let right = self.cmp(columns)?;
            self.want(&left, true, "&")?;
            self.want(&right, true, "&")?;
            left = RowExpr::Condition(Box::new(Condition::And(left, right)));
        }
        Ok(left)
    }

    /// `cmp := sum (comparison sum)?`.
    fn cmp(&mut self, columns: &Columns<'_>) -> Result<RowExpr, QqlError> {
        let left = self.sum(columns)?;
        let Some(&Token::Compare(cmp)) = self.peek() else {
            return Ok(left);
        };
        if let RowExpr::Condition(c) = &left
            && let Condition::Not(_) = **c
        {
            // As in the DSL: `!a > b` reads as `(!a) > b`, rarely what is meant.
            return Err(self.error("`!a > b` は書けません。!(a > b) と書きます"));
        }
        self.at += 1;
        let right = self.sum(columns)?;
        if matches!(self.peek(), Some(Token::Compare(_))) {
            return Err(self.error("比較は続けて書けません（a < b & b < c と書きます）"));
        }
        let symbol = ["<", "<=", ">", ">=", "==", "!="][cmp as usize];
        self.want(&left, false, symbol)?;
        self.want(&right, false, symbol)?;
        Ok(RowExpr::Condition(Box::new(Condition::Compare(
            cmp, left, right,
        ))))
    }

    /// `sum := term (("+" | "-") term)*`.
    fn sum(&mut self, columns: &Columns<'_>) -> Result<RowExpr, QqlError> {
        let mut left = self.term(columns)?;
        loop {
            let op = if self.eat('+') {
                '+'
            } else if self.eat('-') {
                '-'
            } else {
                return Ok(left);
            };
            let right = self.term(columns)?;
            self.want(&left, false, &op.to_string())?;
            self.want(&right, false, &op.to_string())?;
            left = RowExpr::Binary(op, Box::new(left), Box::new(right));
        }
    }

    fn term(&mut self, columns: &Columns<'_>) -> Result<RowExpr, QqlError> {
        let mut left = self.unary(columns)?;
        loop {
            let op = if self.eat('*') {
                '*'
            } else if self.eat('/') {
                '/'
            } else {
                return Ok(left);
            };
            let right = self.unary(columns)?;
            // As in the DSL, a condition times a number is the number where it holds and 0
            // where it does not.
            let weight = op == '*' && self.is_condition(&left) != self.is_condition(&right);
            if !weight {
                self.want(&left, false, &op.to_string())?;
                self.want(&right, false, &op.to_string())?;
            }
            left = RowExpr::Binary(op, Box::new(left), Box::new(right));
        }
    }

    fn unary(&mut self, columns: &Columns<'_>) -> Result<RowExpr, QqlError> {
        if self.eat('-') {
            let x = self.unary(columns)?;
            self.want(&x, false, "-")?;
            return Ok(RowExpr::Neg(Box::new(x)));
        }
        if self.eat('!') {
            let x = self.unary(columns)?;
            self.want(&x, true, "!")?;
            return Ok(RowExpr::Condition(Box::new(Condition::Not(x))));
        }
        if self.eat('(') {
            let inner = self.row(columns)?;
            self.expect(')')?;
            return Ok(inner);
        }
        match self.peek().cloned() {
            Some(Token::Number(v)) => {
                self.at += 1;
                Ok(RowExpr::Number(v))
            }
            Some(Token::Ident(name))
                if name == "if" && self.tokens.get(self.at + 1) == Some(&Token::Punct('(')) =>
            {
                self.at += 2;
                let condition = self.row(columns)?;
                self.want(&condition, true, "if")?;
                self.expect(',')?;
                let x = self.row(columns)?;
                self.want(&x, false, "if")?;
                self.expect(')')?;
                Ok(RowExpr::Condition(Box::new(Condition::If(condition, x))))
            }
            Some(Token::Ident(name)) => {
                self.at += 1;
                if self.peek() == Some(&Token::Punct('(')) {
                    if self.having && AGG_FUNCTIONS.contains(&name.as_str()) {
                        // `having` reads the values the `agg` entries made, by their names: it
                        // does not calculate (`max(r) > 0` is `agg` {"max_r": "max(r)"}, `max_r > 0`).
                        let arg = self.call_text();
                        let label = if !arg.is_empty()
                            && arg.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                            && !arg.starts_with(|c: char| c.is_ascii_digit())
                        {
                            format!("{name}_{arg}")
                        } else {
                            format!("{name}_value")
                        };
                        return Err(self.error(format!(
                            "having の中では集計 `{name}(...)` を計算できません。having は agg に付けた名前の列を読む条件です。agg に {{\"{label}\": \"{name}({arg})\"}} と足して、having は \"{label} > 0\" のように名前で書きます"
                        )));
                    }
                    return Err(self.error(format!(
                        "`{name}(...)` は使えません。列の名前と + - * /、比較、& | !、if(条件, 式) で書きます"
                    )));
                }
                let (c, condition) = columns(&name)
                    .ok_or_else(|| self.error(format!("列 `{name}` はありません")))?;
                if condition {
                    self.conditions.push(c);
                }
                Ok(RowExpr::Column(c))
            }
            _ => Err(self.error("式が必要です")),
        }
    }

    /// A daily value; `daily_excess(...)` only when `outer` (not inside `matched` or
    /// `pool`).
    fn daily(&mut self, name: &str, columns: &Columns<'_>, outer: bool) -> Result<Daily, QqlError> {
        let daily = match name {
            "daily_mean" | "daily_excess" => {
                self.expect('(')?;
                let x = self.row(columns)?;
                self.expect(')')?;
                if name == "daily_mean" {
                    Daily::Mean(x)
                } else if outer {
                    Daily::Excess(x)
                } else {
                    return Err(self.error("matched・pool の中に daily_excess は書けません"));
                }
            }
            "rank_corr" => {
                self.expect('(')?;
                let x = self.row(columns)?;
                self.expect(',')?;
                let y = self.row(columns)?;
                self.expect(')')?;
                Daily::RankCorr(x, y)
            }
            _ => {
                return Err(self.error(format!(
                    "`{name}` は日ごとの集計ではありません（daily_mean、daily_excess、rank_corr）"
                )));
            }
        };
        Ok(daily)
    }
}

/// Parses one `agg` entry; `columns` resolves a column name.
pub fn parse_agg(text: &str, columns: &Columns<'_>) -> Result<Agg, QqlError> {
    let what = format!("agg `{text}`");
    let tokens = tokenize(text, &what)?;
    let mut p = Parser::new(&tokens, &what);
    let agg = p.agg(columns, true)?;
    p.end()?;
    Ok(agg)
}

/// Parses a table's `having`: a condition over the columns `columns` resolves (the
/// aggregations' values), named `what` in its errors.
pub fn parse_having(text: &str, columns: &Columns<'_>, what: &str) -> Result<RowExpr, QqlError> {
    let tokens = tokenize(text, what)?;
    let mut p = Parser::new(&tokens, what);
    p.having = true;
    let condition = p.row(columns)?;
    p.end()?;
    p.want(&condition, true, "having")?;
    Ok(condition)
}

impl Parser<'_> {
    /// An aggregation; `matched(...)` only when `outer`.
    fn agg(&mut self, columns: &Columns<'_>, outer: bool) -> Result<Agg, QqlError> {
        let p = self;
        let name = p.ident()?;
        let one = |p: &mut Parser<'_>| -> Result<RowExpr, QqlError> {
            p.expect('(')?;
            let x = p.row(columns)?;
            p.expect(')')?;
            Ok(x)
        };
        let agg = match name.as_str() {
            "count" | "days" => {
                p.expect('(')?;
                p.expect(')')?;
                if name == "count" {
                    Agg::Count
                } else {
                    Agg::Days
                }
            }
            "mean" => Agg::Mean(one(&mut *p)?),
            "win" => Agg::Win(one(&mut *p)?),
            "known" => Agg::Known(one(&mut *p)?),
            "median" => Agg::Median(one(&mut *p)?),
            "std" => Agg::Std(one(&mut *p)?),
            "sum" => Agg::Sum(one(&mut *p)?),
            "sumsq" => Agg::SumSq(one(&mut *p)?),
            "min" => Agg::Min(one(&mut *p)?),
            "max" => Agg::Max(one(&mut *p)?),
            "quantile" => {
                p.expect('(')?;
                let x = p.row(columns)?;
                p.expect(',')?;
                let q = p.number()?;
                p.expect(')')?;
                if !(0.0..=1.0).contains(&q) {
                    return Err(p.error("quantile の p は0以上1以下です"));
                }
                Agg::Quantile(x, q)
            }
            "daily_mean" | "daily_excess" | "rank_corr" => {
                Agg::Daily(p.daily(&name, columns, outer)?)
            }
            "t_nonoverlap" => {
                p.expect('(')?;
                let inner = p.ident()?;
                let daily = p.daily(&inner, columns, outer)?;
                p.expect(',')?;
                let h = p.integer()?;
                p.expect(')')?;
                Agg::TNonoverlap(daily, h)
            }
            "matched" | "matched_sd" | "matched_quantile" if outer => {
                p.expect('(')?;
                let inner = p.agg(columns, false)?;
                let spread = match name.as_str() {
                    "matched" => Spread::Mean,
                    "matched_sd" => Spread::Sd,
                    _ => {
                        p.expect(',')?;
                        let q = p.number()?;
                        if !(0.0..=1.0).contains(&q) {
                            return Err(p.error("matched_quantile の p は0以上1以下です"));
                        }
                        Spread::Quantile(q)
                    }
                };
                p.expect(')')?;
                Agg::Matched(Box::new(inner), spread)
            }
            "pool" if outer => {
                p.expect('(')?;
                let inner = p.agg(columns, false)?;
                p.expect(')')?;
                Agg::Pool(Box::new(inner))
            }
            "matched" | "matched_sd" | "matched_quantile" | "pool" => {
                return Err(p.error(format!("matched・pool の中に `{name}` は書けません")));
            }
            _ => {
                return Err(p.error(format!(
                "`{name}` という集計はありません（count, days, known, mean, win, median, quantile, std, min, max, daily_mean, daily_excess, rank_corr, t_nonoverlap, matched, matched_sd, matched_quantile, pool）"
            )));
            }
        };
        Ok(agg)
    }
}

/// Parses one `measure` entry.
/// A `measure` column; `exits` gives a query exit's index and horizon by name.
pub fn parse_measure(
    text: &str,
    exits: &dyn Fn(&str) -> Option<(usize, usize)>,
) -> Result<Measure, QqlError> {
    let what = format!("measure `{text}`");
    let tokens = tokenize(text, &what)?;
    let mut p = Parser::new(&tokens, &what);
    let name = p.ident()?;
    p.expect('(')?;
    if EXIT_MEASURES.contains(&name.as_str()) {
        let exit = p.ident()?;
        p.expect(')')?;
        p.end()?;
        return exits(&exit)
            .map(|(k, h)| match name.as_str() {
                "exit_return" => Measure::Exit(k, h),
                "exit_state" => Measure::ExitState(k, h),
                "exit_peak" => Measure::ExitPeak(k, h),
                _ => Measure::ExitTrough(k, h),
            })
            .ok_or_else(|| p.error(format!("`{exit}` は exits にありません")));
    }
    if NO_ARGUMENT.contains(&name.as_str()) {
        p.expect(')')?;
        p.end()?;
        return Ok(match name.as_str() {
            "open_gap" => Measure::OpenGap,
            "delisting_days" => Measure::DelistingDays,
            "delisting_calendar_days" => Measure::DelistingCalendarDays,
            "delisting_reason" => Measure::DelistingReason,
            _ => Measure::AnnouncedBefore,
        });
    }
    let h = p.integer()?;
    // fwd_max_return(h, k): from session k + 1.
    let k = if name == "fwd_max_return" && p.eat(',') {
        let k = p.number()?;
        if k.fract() != 0.0 || k < 0.0 || k >= h as f64 {
            return Err(p.error("k は0以上で h より小さい整数です（k + 1 日目から h 日目の高値）"));
        }
        k as usize
    } else {
        0
    };
    p.expect(')')?;
    p.end()?;
    if h > MAX_HORIZON {
        return Err(p.error(format!("h は{MAX_HORIZON}以下です")));
    }
    match name.as_str() {
        "fwd_return" => Ok(Measure::FwdReturn(h)),
        "fwd_open_return" => Ok(Measure::FwdOpenReturn(h)),
        "fwd_excess" => Ok(Measure::FwdExcess(h)),
        "fwd_max_return" => Ok(Measure::FwdMax(h, k)),
        "fwd_days_to_max" => Ok(Measure::FwdDaysToMax(h)),
        "fwd_min_return" => Ok(Measure::FwdMin(h)),
        "fwd_min_vs_close" => Ok(Measure::FwdMinClose(h)),
        "delisted_within" => Ok(Measure::DelistedWithin(h)),
        "mkt_return" => Ok(Measure::Benchmark(Benchmark::Market, h)),
        "mkt_capw_return" => Ok(Measure::Benchmark(Benchmark::MarketCapw, h)),
        "budget_return" => Ok(Measure::Benchmark(Benchmark::Budget, h)),
        "budget_capw_return" => Ok(Measure::Benchmark(Benchmark::BudgetCapw, h)),
        _ => Err(p.error(format!(
            "`{name}` は測る側の列ではありません（{}）",
            MEASURE_FUNCTIONS
                .map(|f| if EXIT_MEASURES.contains(&f) {
                    format!("{f}(出口の名前)")
                } else if f == "fwd_max_return" {
                    format!("{f}(h)、{f}(h, k)")
                } else if NO_ARGUMENT.contains(&f) {
                    format!("{f}()")
                } else {
                    format!("{f}(h)")
                })
                .join("、")
        ))),
    }
}

/// A `group_by` entry before its DSL argument is compiled.
pub enum KeySpec {
    Year,
    Month,
    Date,
    Code,
    Weekday,
    FillWeekday,
    /// `segment(n)`.
    Segment(usize),
    /// `part(YYYY-MM-DD)`: the date's day number.
    Part(i32),
    /// The DSL text of the condition.
    Regime(String),
    /// The DSL text of the value, the number of buckets, and whether `full` was given.
    Bucket(String, usize, bool),
    /// The DSL text of the group key (a `sector33` input).
    Sector(String),
    /// The DSL text of the number.
    Key(String),
    /// `stratum(1)` / `stratum(2)`, as 0 / 1.
    Stratum(usize),
}

/// Parses one `group_by` entry. The argument of `regime` / `bucket` is DSL text, split at
/// the last top-level comma for `bucket`.
/// The most sessions of a `segment(n)`.
pub const MAX_SEGMENT: usize = 1000;

pub fn parse_key(text: &str) -> Result<KeySpec, QqlError> {
    let trimmed = text.trim();
    let invalid = || {
        QqlError::new(
            "QQL_INVALID_GROUP_BY",
            format!(
                "group_by `{trimmed}`: year(date)、month(date)、weekday(date)（判断日の曜日）、weekday(fill_date)（約定日＝翌営業日の曜日）、segment(n)（暦のn営業日ごとの区間）、part(YYYY-MM-DD)（その日より前を0・以後を1に分ける）、date、code、regime(条件式)、bucket(式, k)、sector(業種の入力)、key(整数の式)、stratum(1) / stratum(2)（sample_matched の by の層）のどれかで書きます"
            ),
        )
    };
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    match compact.as_str() {
        "year(date)" => return Ok(KeySpec::Year),
        "month(date)" => return Ok(KeySpec::Month),
        "date" => return Ok(KeySpec::Date),
        "code" => return Ok(KeySpec::Code),
        "weekday(date)" => return Ok(KeySpec::Weekday),
        "weekday(fill_date)" => return Ok(KeySpec::FillWeekday),
        _ => {}
    }
    let (name, rest) = trimmed.split_once('(').ok_or_else(invalid)?;
    let inner = rest.trim_end().strip_suffix(')').ok_or_else(invalid)?;
    match name.trim() {
        "segment" => match inner.trim().parse::<usize>() {
            Ok(n) if (1..=MAX_SEGMENT).contains(&n) => Ok(KeySpec::Segment(n)),
            _ => Err(QqlError::new(
                "QQL_INVALID_GROUP_BY",
                format!("group_by `{trimmed}`: segment(n) の n は1以上{MAX_SEGMENT}以下の整数です"),
            )),
        },
        "part" => match qrp_data::Date::parse(inner.trim()) {
            Some(d) => Ok(KeySpec::Part(d.0)),
            None => Err(QqlError::new(
                "QQL_INVALID_GROUP_BY",
                format!("group_by `{trimmed}`: part(YYYY-MM-DD) には日付を書きます"),
            )),
        },
        "stratum" => match inner.trim() {
            "1" => Ok(KeySpec::Stratum(0)),
            "2" => Ok(KeySpec::Stratum(1)),
            _ => Err(invalid()),
        },
        // An empty argument is told as such (it was "式が空です（式: ）" from the compiler of the DSL).
        "regime" | "sector" | "key" if inner.trim().is_empty() => Err(QqlError::new(
            "DSL_EMPTY_EXPRESSION",
            format!("group_by `{trimmed}`: {}", empty_key_hint(name.trim())),
        )),
        "regime" => Ok(KeySpec::Regime(inner.trim().to_owned())),
        "sector" => Ok(KeySpec::Sector(inner.trim().to_owned())),
        "key" => Ok(KeySpec::Key(inner.trim().to_owned())),
        "bucket" => {
            let last = top_level_last_comma(inner).ok_or_else(invalid)?;
            // `bucket(x, k, full)`: the last argument may be the word `full`.
            let full = inner[last + 1..].trim() == "full";
            let body = if full { &inner[..last] } else { inner };
            let comma = top_level_last_comma(body).ok_or_else(invalid)?;
            if body[..comma].trim().is_empty() {
                return Err(QqlError::new(
                    "DSL_EMPTY_EXPRESSION",
                    format!("group_by `{trimmed}`: {}", empty_key_hint("bucket")),
                ));
            }
            let k: usize = body[comma + 1..].trim().parse().map_err(|_| invalid())?;
            if !(2..=100).contains(&k) {
                return Err(QqlError::new(
                    "QQL_INVALID_GROUP_BY",
                    format!("group_by `{trimmed}`: bucket の k は2以上100以下です"),
                ));
            }
            Ok(KeySpec::Bucket(body[..comma].trim().to_owned(), k, full))
        }
        _ => Err(invalid()),
    }
}

/// What to write inside the parentheses of a `group_by` entry that has nothing there.
fn empty_key_hint(name: &str) -> String {
    match name {
        "key" => "key( ) の中が空です。グループにする整数の式を書きます（式の値そのものがグループの名前になります。例: key(digital_score(x, 0.99, 10))、x は let や inputs で付けた名前）".to_owned(),
        "regime" => "regime( ) の中が空です。条件式を書きます（例: regime(rolling_rank(m, 250) <= 0.2)、m は let や inputs で付けた名前）".to_owned(),
        "sector" => "sector( ) の中が空です。inputs に `input g: sector33` と書いた g の名前を書きます（例: sector(g)）".to_owned(),
        _ => "bucket( , k) の式が空です。式と k（2〜100）を書きます（例: bucket(rolling_rank(m, 250), 5)、m は let や inputs で付けた名前）".to_owned(),
    }
}

fn top_level_last_comma(text: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut in_string = false;
    let mut last = None;
    for (i, c) in text.char_indices() {
        match c {
            '"' => in_string = !in_string,
            '(' if !in_string => depth += 1,
            ')' if !in_string => depth -= 1,
            ',' if !in_string && depth == 0 => last = Some(i),
            _ => {}
        }
    }
    last
}

/// One identifier of DSL text that is a bare name (not a field, an alias before `.`, a
/// function, a named argument or a parameter): its byte range.
fn bare_names(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let prev_significant =
        |at: usize| -> Option<u8> { text[..at].bytes().rev().find(|b| !b.is_ascii_whitespace()) };
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            i += 1;
        } else if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let next = text[i..].bytes().find(|b| !b.is_ascii_whitespace());
            let after_next = text[i..].trim_start().as_bytes().get(1).copied();
            let prev = prev_significant(start);
            let field = prev == Some(b'.') || prev == Some(b'$');
            let call_or_alias = next == Some(b'(') || next == Some(b'.');
            let named = next == Some(b'=') && after_next != Some(b'=');
            if !field && !call_or_alias && !named {
                out.push((start, i));
            }
        } else if b.is_ascii_digit() {
            // A number, with its exponent (`1e5` is not a name).
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'_')
            {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    out
}

/// The names called as functions in DSL text (an identifier before `(`).
fn called_names(text: &str) -> BTreeSet<String> {
    let bytes = text.as_bytes();
    let mut out = BTreeSet::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            i += 1;
        } else if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if text[i..].trim_start().starts_with('(') {
                out.insert(text[start..i].to_owned());
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Rejects DSL text (of `let`, `where`, `universe` or `group_by`) that reads a value after
/// the decision day: a measure column's name or a measure function.
pub fn reject_lookahead<M>(
    text: &str,
    place: &str,
    measures: &BTreeMap<String, M>,
) -> Result<(), QqlError> {
    for (start, end) in bare_names(text) {
        let name = &text[start..end];
        if measures.contains_key(name) {
            return Err(QqlError::new(
                "QQL_LOOKAHEAD",
                format!(
                    "{place}: 測る側の列 `{name}`（判断日より後の値）は {place} では使えません。measure の列は agg だけで使えます"
                ),
            ));
        }
    }
    for name in called_names(text) {
        if MEASURE_FUNCTIONS.contains(&name.as_str()) {
            return Err(QqlError::new(
                "QQL_LOOKAHEAD",
                format!("{place}: `{name}`（判断日より後の値）は measure でだけ使えます"),
            ));
        }
    }
    Ok(())
}

/// The bare names of DSL text that are `let` names.
pub fn let_references<'a>(text: &str, lets: &'a BTreeMap<String, String>) -> Vec<&'a str> {
    bare_names(text)
        .into_iter()
        .filter_map(|(s, e)| lets.get_key_value(&text[s..e]).map(|(k, _)| k.as_str()))
        .collect()
}

/// Where `text` reads a `let` of `lets` by its bare name: the byte range of each, in order.
pub(crate) fn let_spans<T>(text: &str, lets: &BTreeMap<String, T>) -> Vec<(usize, usize)> {
    bare_names(text)
        .into_iter()
        .filter(|(s, e)| lets.contains_key(&text[*s..*e]))
        .collect()
}

/// DSL text with every bare `let` name replaced by its (already expanded) text in
/// parentheses.
pub fn substitute(text: &str, expanded: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (start, end) in bare_names(text) {
        if let Some(value) = expanded.get(&text[start..end]) {
            out.push_str(&text[last..start]);
            out.push('(');
            out.push_str(value);
            out.push(')');
            last = end;
        }
    }
    out.push_str(&text[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_names_skip_fields_calls_aliases_named_arguments_and_strings() {
        let text = "s.adj_close / rolling_max(s.adj_close, 250) + prox * x - $p + ema(x, 5, start=\"2024-01-01\") == y";
        let names: Vec<&str> = bare_names(text)
            .into_iter()
            .map(|(s, e)| &text[s..e])
            .collect();
        assert_eq!(names, vec!["prox", "x", "x", "y"]);
    }

    #[test]
    fn substitution_parenthesizes_let_values() {
        let mut lets = BTreeMap::new();
        lets.insert("prox".to_owned(), "s.adj_close / 2".to_owned());
        assert_eq!(
            substitute("prox >= 0.95", &lets),
            "(s.adj_close / 2) >= 0.95"
        );
    }

    #[test]
    fn row_expressions_follow_precedence() {
        let tokens = tokenize("a - b * 2", "t").unwrap();
        let columns = |name: &str| match name {
            "a" => Some((0, false)),
            "b" => Some((1, false)),
            _ => None,
        };
        let expr = Parser::new(&tokens, "t").row(&columns).unwrap();
        let values = [10.0, 3.0];
        assert_eq!(expr.eval(&|c| values[c]), 4.0);
        assert!(
            RowExpr::Binary(
                '/',
                Box::new(RowExpr::Number(1.0)),
                Box::new(RowExpr::Number(0.0))
            )
            .eval(&|_| 0.0)
            .is_nan()
        );
    }

    /// Conditions: `|` below `&` below a comparison below `+ -`, `!` as tight as unary `-`
    /// (as in the DSL), in three values; `if(c, x)` keeps `x` where `c` is true.
    #[test]
    fn conditions_evaluate_in_three_values() {
        // `c` and `d` hold conditions (lets whose value is a Condition).
        let columns = |name: &str| {
            let c = ["a", "b", "if", "c", "d"].iter().position(|c| *c == name)?;
            Some((c, c >= 3))
        };
        let eval = |text: &str, row: [f64; 5]| {
            let tokens = tokenize(text, "t").unwrap();
            let mut p = Parser::new(&tokens, "t");
            let x = p.row(&columns).unwrap();
            p.end().unwrap();
            x.eval(&|c| row[c])
        };
        let nan = f64::NAN;
        assert_eq!(eval("a + 1 > b", [1.0, 1.5, 0.0, 0.0, 0.0]), 1.0);
        assert_eq!(
            eval("a > 0 & b > 0 | a < 0", [-1.0, -1.0, 0.0, 0.0, 0.0]),
            1.0
        );
        assert_eq!(eval("!(a > 0) & b > 0", [1.0, 1.0, 0.0, 0.0, 0.0]), 0.0);
        assert_eq!(eval("a > 0 & b > 0", [-1.0, nan, 0.0, 0.0, 0.0]), 0.0);
        assert!(eval("a > 0 & b > 0", [1.0, nan, 0.0, 0.0, 0.0]).is_nan());
        assert_eq!(eval("a > 0 | b > 0", [1.0, nan, 0.0, 0.0, 0.0]), 1.0);
        assert!(eval("!(b > 0)", [1.0, nan, 0.0, 0.0, 0.0]).is_nan());
        assert_eq!(eval("a != b", [1.0, 2.0, 0.0, 0.0, 0.0]), 1.0);
        assert_eq!(eval("if(a >= 1, b * 2)", [1.0, 3.0, 0.0, 0.0, 0.0]), 6.0);
        assert!(eval("if(a >= 1, b)", [0.0, 3.0, 0.0, 0.0, 0.0]).is_nan());
        assert!(eval("if(c, a)", [1.0, 0.0, 0.0, nan, 0.0]).is_nan());
        // Condition columns, and a condition times a number (as in the DSL).
        assert_eq!(eval("c & !d", [0.0, 0.0, 0.0, 1.0, 0.0]), 1.0);
        assert!(eval("c | d", [0.0, 0.0, 0.0, 0.0, nan]).is_nan());
        assert_eq!(eval("(a > 0) * b + c * 2", [1.0, 3.0, 0.0, 0.0, 0.0]), 3.0);
        assert_eq!(eval("!(a > 0) & c", [-1.0, 0.0, 0.0, 1.0, 0.0]), 1.0);
        // A column named `if` is a column unless called.
        assert_eq!(eval("if + 1", [0.0, 0.0, 4.0, 0.0, 0.0]), 5.0);
        let refused = |text: &str| {
            let tokens = tokenize(text, "t")?;
            let mut p = Parser::new(&tokens, "t");
            p.row(&columns)?;
            p.end()
        };
        assert!(refused("a < b < 1").is_err());
        assert!(refused("a = b").is_err());
        assert!(refused("a & > 0").is_err());
        // `!` before a comparison is refused by its form, as in the DSL (DSL_NOT_PRECEDENCE),
        // also in parentheses: a comparison of a condition is a type error anyway.
        assert!(refused("!c > 0").is_err());
        assert!(refused("!(a > 0) == 1").is_err());
        assert!(refused("if(a > 0)").is_err());
        // As in the DSL, a number is not a condition nor a condition a number.
        let mismatch = |text: &str| refused(text).unwrap_err().code;
        for text in [
            "a & b",
            "!a",
            "a > 0 | b",
            "if(a, b)",
            "if(a > 0, c)",
            "c > 0",
            "(a > 0) == (b > 0)",
            "c + 1",
            "-c",
            "c * d",
            "(a > 0) / 2",
        ] {
            assert_eq!(mismatch(text), "QQL_TYPE_MISMATCH", "{text}");
        }
    }

    #[test]
    fn aggregations_parse() {
        let columns = |name: &str| (name == "r").then_some((0, false));
        assert_eq!(parse_agg("count()", &columns).unwrap(), Agg::Count);
        assert!(matches!(
            parse_agg("t_nonoverlap(rank_corr(r, r), 20)", &columns).unwrap(),
            Agg::TNonoverlap(Daily::RankCorr(_, _), 20)
        ));
        assert_eq!(
            parse_agg("mean(q)", &columns).unwrap_err().code,
            "QQL_INVALID_EXPRESSION"
        );
        // The unknown column's error names the columns the query has; another error passes.
        let unknown = naming_columns(parse_agg("mean(q)", &columns).unwrap_err(), ["r", "x"]);
        assert!(
            unknown.message.ends_with("（この問い合わせの列: r, x）"),
            "{}",
            unknown.message
        );
        let other = parse_agg("nothing(r)", &columns).unwrap_err();
        let message = other.message.clone();
        assert_eq!(naming_columns(other, ["r"]).message, message);
    }

    #[test]
    fn keys_parse() {
        assert!(matches!(parse_key("year( date )").unwrap(), KeySpec::Year));
        match parse_key("bucket(rank(s.close), 5)").unwrap() {
            KeySpec::Bucket(x, 5, false) => assert_eq!(x, "rank(s.close)"),
            _ => panic!(),
        }
        assert!(parse_key("bucket(x, 1)").is_err());
        match parse_key("bucket(rank(s.close), 5, full)").unwrap() {
            KeySpec::Bucket(x, 5, true) => assert_eq!(x, "rank(s.close)"),
            _ => panic!(),
        }
        assert!(parse_key("bucket(x, full)").is_err());
        assert!(parse_key("bucket(x, 1, full)").is_err());
    }

    #[test]
    fn lookahead_is_refused() {
        let mut measures = BTreeMap::new();
        measures.insert("r20".to_owned(), Measure::FwdReturn(20));
        assert_eq!(
            reject_lookahead("r20 > 0", "where", &measures)
                .unwrap_err()
                .code,
            "QQL_LOOKAHEAD"
        );
        assert_eq!(
            reject_lookahead("fwd_return(5) > 0", "let `x`", &measures)
                .unwrap_err()
                .code,
            "QQL_LOOKAHEAD"
        );
        assert!(reject_lookahead("s.r20 > 0", "where", &measures).is_ok());
    }
}
