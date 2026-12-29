//! A search request (JSON) checked and compiled: its canonical form and id, the DSL roots
//! to evaluate, and the measure columns, keys and aggregations computed from them.

use std::collections::{BTreeMap, BTreeSet};

use qrp_data::Date;
use qrp_dsl::expand::{self, FeatureLookup};
use qrp_dsl::{Kind, Program, Scope};
use qrp_strategy::ExitRule;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::QqlError;
use crate::exit::{DEFAULT_LOTS, Exit, Prices};
use crate::exit_notes;
use crate::expr::{
    Agg, Columns, GroupKey, KeySpec, MAX_HORIZON, Measure, RowExpr, let_references, parse_agg,
    parse_having, parse_key, parse_measure, reject_lookahead, substitute,
};

/// The input declarations of every DSL expression when the query gives none.
pub const DEFAULT_INPUTS: &str = "input primary s: equity_bar";

/// Rows a search returns when `limit` is not given.
pub const DEFAULT_LIMIT: usize = 200;

/// The most rows a search returns.
pub const MAX_LIMIT: usize = 10_000;

/// The most bytes a detail table may hold for its `offset + limit` rows.
const MAX_DETAIL_BYTES: usize = 64_000_000;

/// A detail row's own bytes besides its values: the vector's header and the allocation's.
const DETAIL_ROW_OVERHEAD: usize = 64;

/// The most rows `offset` may skip.
pub const MAX_OFFSET: usize = 1_000_000;

/// The most `group_by` keys.
pub const MAX_KEYS: usize = 4;

/// Names that a column cannot take: the row's own columns.
const RESERVED: [&str; 2] = ["date", "code"];

const FIELDS: [&str; 19] = [
    "kind",
    "period",
    "universe",
    "codes",
    "dates",
    "inputs",
    "let",
    "where",
    "entries",
    "exits",
    "measure",
    "sample_matched",
    "group_by",
    "agg",
    "having",
    "order_by",
    "limit",
    "offset",
    "tables",
];

/// The seeds `sample_matched` draws when it does not say, and the most it may draw.
pub const DEFAULT_SEEDS: usize = 20;
pub const MAX_SEEDS: usize = 100;

/// The fields of an exit.
const EXIT_FIELDS: [&str; 9] = [
    "strategy",
    "declarations",
    "exit",
    "exit_held",
    "exit1",
    "horizon",
    "lots",
    "commission_rate",
    "slippage_bps",
];

/// The most lots an exit's position may hold.
pub const MAX_LOTS: u64 = 1000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UniverseKind {
    /// The universe of the expressions (population.md rules 1, 2, 4–6).
    All,
    /// The universe with the buying rules 3 and 8 of the Settings (the Strategy's
    /// candidates).
    InBudget,
}

/// One DSL expression to evaluate for every instrument (or the market) and day.
pub struct Root {
    pub program: Program,
    /// Whether an instrument's value is unknown on days it is not in the universe.
    pub primary_admission: bool,
    /// Whether the output is per instrument (otherwise the market's, the same for every
    /// instrument of the day).
    pub instrument: bool,
}

/// What a root's values are used for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Column {
    /// A `let` column: its root.
    Let(usize),
    /// A `measure` column: its index into [`Search::measures`].
    Measure(usize),
    /// A `let` column that joins Entries (`entry_lit`) and conditions with `!`, `&` and `|`:
    /// its index into [`Search::trees`].
    Tree(usize),
    /// A `let` column that no table reads (every table aggregates, and no aggregation
    /// names it): not evaluated.
    Unread,
}

/// Conditions joined with `!`, `&` and `|` outside the DSL: the leaves are roots (an Entry's
/// condition, which is a program under its Strategy's declarations, or a condition of the
/// query's own), so an Entry can stand beside other conditions without sharing a program
/// with them. The values are a condition's: 1 holds, 0 does not, anything else unknown;
/// unknown joins as in the DSL (false `&` unknown is false, true `|` unknown is true).
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Cond {
    Root(usize),
    Not(Box<Cond>),
    And(Vec<Cond>),
    Or(Vec<Cond>),
}

impl Cond {
    pub fn value(&self, root: &impl Fn(usize) -> f64) -> f64 {
        match self {
            Cond::Root(k) => root(*k),
            Cond::Not(inner) => match inner.value(root) {
                1.0 => 0.0,
                0.0 => 1.0,
                _ => f64::NAN,
            },
            Cond::And(terms) => {
                let mut unknown = false;
                for term in terms {
                    match term.value(root) {
                        0.0 => return 0.0,
                        1.0 => {}
                        _ => unknown = true,
                    }
                }
                if unknown { f64::NAN } else { 1.0 }
            }
            Cond::Or(terms) => {
                let mut unknown = false;
                for term in terms {
                    match term.value(root) {
                        1.0 => return 1.0,
                        0.0 => {}
                        _ => unknown = true,
                    }
                }
                if unknown { f64::NAN } else { 0.0 }
            }
        }
    }

    /// Every root the tree reads, to read or to renumber.
    pub fn roots_mut(&mut self, f: &mut impl FnMut(&mut usize)) {
        match self {
            Cond::Root(k) => f(k),
            Cond::Not(inner) => inner.roots_mut(f),
            Cond::And(terms) | Cond::Or(terms) => terms.iter_mut().for_each(|t| t.roots_mut(f)),
        }
    }

    pub fn roots(&self) -> Vec<usize> {
        let mut out = Vec::new();
        self.clone().roots_mut(&mut |k| out.push(*k));
        out
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Order {
    /// The output column.
    pub column: usize,
    pub descending: bool,
}

/// A checked search.
pub struct Search {
    pub from: Date,
    pub to: Date,
    pub universe: UniverseKind,
    /// The canonical query (every default written out) and its id (SHA-256 of its JSON).
    pub canonical: Value,
    pub id: String,
    /// The search a template (`feature`, `condition`) is written as, canonical; `None` for a
    /// `search`.
    pub expanded: Option<Value>,
    /// The saved Features the texts call, with the version each call resolved to (a call
    /// that names no version is the latest at the compile).
    pub features: Vec<Value>,
    pub roots: Vec<Root>,
    /// The named columns of a row (`let` names, then `measure` names), by name order.
    pub names: Vec<String>,
    pub columns: Vec<Column>,
    pub measures: Vec<Measure>,
    /// The root of `where`.
    pub filter: Option<usize>,
    /// The terms of `where` that are `entry_lit(name)` or `!entry_lit(name)` (joined with `&`
    /// to the rest): the root of that Entry's condition, and whether the row must not have
    /// it lit.
    pub entry_where: Vec<(usize, bool)>,
    /// The conditions that join Entries with `|` or inside `!( … )` ([`Cond`]): those of the
    /// `let` columns ([`Column::Tree`]) and of `where`.
    pub trees: Vec<Cond>,
    /// The terms of `where` that are such conditions (joined with `&` to the rest): a row
    /// must have each hold.
    pub where_trees: Vec<usize>,
    /// The roots of the Entries' conditions the query reads (`entries`), by name. A day on
    /// which the Strategy buys nothing (a usable delisting notice, supervision) is not lit
    /// on them, as in `grade.entry`; the answer counts each one's lit, not lit and unknown
    /// rows.
    pub entry_roots: Vec<(String, usize)>,
    /// The tables the rows go to: the query's own (`group_by`, `agg`, `order_by`, `limit`;
    /// the detail rows without `agg`), then those of `tables`.
    pub tables: Vec<Table>,
    /// The roots of the measures' prices: the adjusted open and close, without the universe.
    pub open: usize,
    pub close: usize,
    /// The root of the unadjusted close (for `in_budget` and the exits).
    pub raw_close: Option<usize>,
    /// The root of the adjusted high (for `fwd_max_return` and `fwd_days_to_max`).
    pub high: Option<usize>,
    /// The root of the adjusted low (for `fwd_min_return` and `fwd_min_vs_close`).
    pub low: Option<usize>,
    /// The exits `exit_return` reads, by name order, and the prices their positions are
    /// followed by.
    pub exits: Vec<Exit>,
    /// What the exits' branches that can never be taken are told as (`exit_notes` of the
    /// answer), in the exits' order: nothing here changes a value.
    pub exit_notes: Vec<Value>,
    pub prices: Option<Prices>,
    /// `sample_matched`, when the aggregations read it.
    pub sample: Option<Sample>,
    /// `sample_matched.by`: the keys (up to 2, each a `regime`, `bucket` or `sector` key)
    /// whose values split the day's universe into strata; the draw takes as many rows from
    /// the pool within each stratum as the day has rows (`where`) in it. (Kept out of
    /// [`Sample`], which the day loop copies.)
    pub by: [Option<GroupKey>; 2],
    /// `codes`: the instruments whose rows are kept (their ids, sorted), when given.
    pub codes: Option<Vec<String>>,
    /// `dates`: the decision days whose rows are kept (sorted), when given.
    pub dates: Option<Vec<Date>>,
}

/// `sample_matched`: per day and seed, as many rows drawn at random (without replacement)
/// from the day's pool (the universe's rows where `pool` holds; every universe row
/// without it) as the day has rows (`where`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sample {
    pub pool: Option<usize>,
    pub seeds: usize,
    pub seed: u64,
    /// Whether an aggregation reads the draws (`matched`), and the whole pool (`pool`,
    /// `daily_excess`).
    pub draws: bool,
    pub pooled: bool,
}

/// One table of a search: its keys and aggregations (none for the detail rows), and how
/// its rows are ordered and capped.
pub struct Table {
    /// The name in `tables` (empty for the query's own table).
    pub name: String,
    pub keys: Vec<GroupKey>,
    pub key_names: Vec<String>,
    pub aggs: Vec<Agg>,
    pub agg_names: Vec<String>,
    /// `having`: the condition over the aggregations' values a group's row must meet.
    pub having: Option<RowExpr>,
    pub order: Vec<Order>,
    pub limit: usize,
    /// Rows (or groups) skipped before the first of the `limit` returned.
    pub offset: usize,
}

impl Table {
    /// Whether the table aggregates (it has `agg`; without `group_by` all rows are one
    /// group) rather than holding the detail rows.
    pub fn grouped(&self) -> bool {
        !self.aggs.is_empty()
    }

    /// The output columns: `date`, `code` and the named columns `names` of the detail rows,
    /// or the keys and aggregations of a grouped table.
    pub fn output_columns(&self, names: &[String]) -> Vec<String> {
        if !self.grouped() {
            let mut out = vec!["date".to_owned(), "code".to_owned()];
            out.extend(names.iter().cloned());
            out
        } else {
            let mut out = self.key_names.clone();
            out.extend(self.agg_names.iter().cloned());
            out
        }
    }
}

impl Search {
    /// What the query's `inputs` restrict the primary input to (the universe, and so the
    /// benchmarks, are theirs).
    pub fn restriction(&self) -> qrp_dsl::Restriction {
        self.roots
            .first()
            .map_or(qrp_dsl::Restriction::ALL, |root| root.program.restriction())
    }

    /// Whether the query's own table aggregates.
    pub fn grouped(&self) -> bool {
        self.tables[0].grouped()
    }

    /// The output columns of the query's own table.
    pub fn output_columns(&self) -> Vec<String> {
        self.tables[0].output_columns(&self.names)
    }

    pub fn horizon(&self) -> usize {
        self.measures.iter().map(|m| m.horizon()).max().unwrap_or(0)
    }
}

fn invalid(code: &'static str, message: impl Into<String>) -> QqlError {
    QqlError::new(code, message)
}

pub(crate) fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub(crate) fn strings(value: &Value, field: &str) -> Result<BTreeMap<String, String>, QqlError> {
    match value {
        Value::Null => Ok(BTreeMap::new()),
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| match v {
                Value::String(s) if !s.trim().is_empty() => Ok((k.clone(), s.trim().to_owned())),
                _ => Err(invalid(
                    "QQL_INVALID_QUERY",
                    format!("{field}.{k} は空でない文字列です"),
                )),
            })
            .collect(),
        _ => Err(invalid(
            "QQL_INVALID_QUERY",
            format!("{field} は名前から文字列へのobjectです"),
        )),
    }
}

pub(crate) fn list(value: &Value, field: &str) -> Result<Vec<String>, QqlError> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(items) => items
            .iter()
            .map(|v| match v {
                Value::String(s) if !s.trim().is_empty() => Ok(s.trim().to_owned()),
                _ => Err(invalid(
                    "QQL_INVALID_QUERY",
                    format!("{field} の要素は空でない文字列です"),
                )),
            })
            .collect(),
        _ => Err(invalid(
            "QQL_INVALID_QUERY",
            format!("{field} は文字列の配列です"),
        )),
    }
}

pub(crate) fn day(value: &Value, field: &str) -> Result<Date, QqlError> {
    value.as_str().and_then(Date::parse).ok_or_else(|| {
        invalid(
            "QQL_INVALID_QUERY",
            format!("{field} はYYYY-MM-DDで指定します"),
        )
    })
}

/// The aliases that the input declarations name.
fn aliases(inputs: &str) -> Vec<String> {
    inputs
        .lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("input")?;
            let rest = rest.trim_start();
            let rest = rest.strip_prefix("primary").unwrap_or(rest);
            let (alias, _) = rest.split_once(':')?;
            Some(alias.trim().to_owned())
        })
        .collect()
}

/// The alias of the primary `equity_bar` input.
fn primary_bar_alias(inputs: &str) -> Option<String> {
    inputs.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("input")?.trim_start();
        let rest = rest.strip_prefix("primary")?.trim_start();
        let (alias, interface) = rest.split_once(':')?;
        (interface.split_whitespace().next() == Some("equity_bar")).then(|| alias.trim().to_owned())
    })
}

/// The roots of a search, deduplicated by canonical form and admission (an evaluation
/// outputs a root once, see `qrp_dsl::evaluate_many`).
struct Roots<'a> {
    inputs: String,
    roots: Vec<Root>,
    seen: BTreeMap<(String, bool), usize>,
    /// The saved Features the DSL texts may call (docs/spec/dsl.md §9), and the versions
    /// the calls resolved to.
    lookup: &'a dyn FeatureLookup,
    features: Vec<Value>,
    /// The roots of the Entries' conditions, by name (`entries`).
    entries: BTreeMap<String, usize>,
}

impl Roots<'_> {
    fn add(
        &mut self,
        place: &str,
        text: &str,
        admission: bool,
        want: Want,
    ) -> Result<usize, QqlError> {
        if text.contains("entry_lit(") {
            // The call alone (a `let` of it, or a name that stands for one) is the Entry's root.
            if !matches!(want, Want::Key)
                && let Some((name, false)) = entry_term(text)
            {
                return self.entries.get(&name).copied().ok_or_else(|| {
                    invalid(
                        "QQL_INVALID_QUERY",
                        format!(
                            "{place}: entry_lit({name}) の Entry `{name}` が entries にありません"
                        ),
                    )
                });
            }
            return Err(invalid(
                "QQL_INVALID_QUERY",
                format!(
                    "{place}: entry_lit(名前) は where と let で、`!`・`&`・`|` と括弧でつなぐ条件としてだけ使えます（関数の引数や比較の中には書けません。式: {text}）"
                ),
            ));
        }
        let source = format!("{}\n{text}", self.inputs);
        let compiled = match want {
            Want::Key => expand::compile_group_key(&source, self.lookup),
            _ => expand::compile_query(&source, self.lookup),
        };
        let compiled = compiled.map_err(|d| {
            QqlError::new(
                d[0].code,
                format!("{place}: {}（式: {text}）", d[0].message),
            )
        })?;
        for call in &compiled.expanded.calls {
            let used =
                json!({"name": call.name, "feature_id": call.feature_id, "version": call.version});
            if !self.features.contains(&used) {
                self.features.push(used);
            }
        }
        self.add_program(place, compiled.program, admission, want)
    }

    fn add_program(
        &mut self,
        place: &str,
        program: Program,
        admission: bool,
        want: Want,
    ) -> Result<usize, QqlError> {
        // A group's value is read by each instrument by its key (as a binary operation reads
        // it), so a `let` of a group value can stand alone.
        let program = match want {
            Want::Key => program,
            _ => program.broadcast_to_instruments(),
        };
        let ty = program.output_type();
        let instrument = match ty.scope {
            Some(Scope::Instrument) => true,
            Some(Scope::Market) => false,
            _ => {
                return Err(invalid(
                    "QQL_SCOPE_UNSUPPORTED",
                    format!("{place}: 銘柄ごとか市場の値の式だけが使えます（この式は {ty}）"),
                ));
            }
        };
        match want {
            Want::Condition if ty.kind != Kind::Condition => {
                return Err(invalid(
                    "QQL_TYPE_MISMATCH",
                    format!("{place}: 条件式（Condition）が必要です（この式は {ty}）"),
                ));
            }
            Want::Key if ty.kind != Kind::Key => {
                return Err(invalid(
                    "QQL_TYPE_MISMATCH",
                    format!(
                        "{place}: 業種の入力（`input g: sector33` の g）が必要です（この式は {ty}）"
                    ),
                ));
            }
            Want::Value | Want::Any if !matches!(ty.kind, Kind::Number(_) | Kind::Condition) => {
                return Err(invalid(
                    "QQL_TYPE_MISMATCH",
                    format!("{place}: 数値か条件の式が必要です（この式は {ty}）"),
                ));
            }
            _ => {}
        }
        let key = (program.canonical().to_owned(), admission);
        if let Some(&k) = self.seen.get(&key) {
            return Ok(k);
        }
        self.roots.push(Root {
            program,
            primary_admission: admission,
            instrument,
        });
        self.seen.insert(key, self.roots.len() - 1);
        Ok(self.roots.len() - 1)
    }
}

#[derive(Clone, Copy)]
enum Want {
    Value,
    Condition,
    /// Any series (an exit's column, checked as a Strategy's).
    Any,
    /// A group key (a `sector33` input).
    Key,
}

/// An exit as the query gives it, with its defaults.
struct ExitText {
    /// The saved Strategy the texts come from (`exits.<name>.strategy`, as written), if any.
    strategy: Option<Value>,
    declarations: String,
    exit: String,
    /// The Exit read only while held (it may read `position`), beside `exit` or alone.
    exit_held: Option<String>,
    exit1: Option<String>,
    horizon: usize,
    lots: u64,
    /// The commission rate and the slippage in basis points, when the exit gives either
    /// above 0.
    costs: Option<(f64, f64)>,
}

impl ExitText {
    /// Whether any of its texts has `word` in it.
    fn reads(&self, word: &str) -> bool {
        [
            Some(&self.declarations),
            Some(&self.exit),
            self.exit_held.as_ref(),
            self.exit1.as_ref(),
        ]
        .into_iter()
        .flatten()
        .any(|t| t.contains(word))
    }

    fn canonical(&self) -> Value {
        // A Strategy as written (its id and version name its texts: a saved version is never
        // rewritten), not the texts it expanded to.
        let mut out = match &self.strategy {
            Some(strategy) => json!({
                "strategy": strategy,
                "horizon": self.horizon,
                "lots": self.lots,
            }),
            None => json!({
                "declarations": self.declarations,
                "exit1": self.exit1,
                "horizon": self.horizon,
                "lots": self.lots,
            }),
        };
        // `exit` is left out when only an `exit_held` is written (it may be).
        if self.strategy.is_none() && !self.exit.is_empty() {
            out["exit"] = json!(self.exit);
        }
        // Written only when given, so that the ids of the queries without it stay.
        if self.strategy.is_none()
            && let Some(held) = &self.exit_held
        {
            out["exit_held"] = json!(held);
        }
        // Written only when given, so that the ids of the queries without them stay.
        if let Some((commission, slippage)) = self.costs {
            out["commission_rate"] = json!(commission);
            out["slippage_bps"] = json!(slippage);
        }
        out
    }

    /// What a sale keeps of its open over the fill price ([`Self::fill`] times the fill's
    /// open) after the costs, as the Preview's engine charges them: the sale's
    /// `(1 − slippage)(1 − commission)` over the fill's commission `1 + commission` (1
    /// without costs).
    fn keep(&self) -> f64 {
        match self.costs {
            Some((commission, slippage)) => {
                (1.0 - slippage / 10_000.0) * (1.0 - commission) / (1.0 + commission)
            }
            None => 1.0,
        }
    }

    /// The fill price over the open: `1 + slippage`.
    fn fill(&self) -> f64 {
        self.costs
            .map_or(1.0, |(_, slippage)| 1.0 + slippage / 10_000.0)
    }
}

/// The Entries of a query (`entries`): name → `{"strategy": {"id", "version"} | {"definition": ...}}`.
/// `entry_lit(name)` is the Strategy's Entry as `grade.entry` counts it lit: the Filter holds
/// and the Entry's score is at or above its threshold (docs/spec/qql.md 2.8), under the
/// Strategy's own declarations, so the Strategy's aliases need not match the query's `inputs`.
struct EntryRule {
    /// The Strategy as written.
    strategy: Value,
    program: Program,
    calls: Vec<expand::Call>,
}

fn entry_rules(
    value: &Value,
    lookup: &dyn FeatureLookup,
    strategies: &StrategyResolver,
) -> Result<BTreeMap<String, EntryRule>, QqlError> {
    let map = match value {
        Value::Null => return Ok(BTreeMap::new()),
        Value::Object(map) => map,
        _ => {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                "entries は名前から Entry（{\"strategy\": {\"id\": ..., \"version\": ...}}）へのobjectです",
            ));
        }
    };
    let mut out = BTreeMap::new();
    for (name, spec) in map {
        let place = format!("entries.{name}");
        if !valid_name(name) {
            return Err(invalid(
                "QQL_INVALID_NAME",
                format!("Entry の名前 `{name}` は英字か_で始まる英数字と_です"),
            ));
        }
        let Value::Object(spec) = spec else {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                format!("{place} は {{\"strategy\": ...}} のobjectです"),
            ));
        };
        if let Some(unknown) = spec.keys().find(|k| k.as_str() != "strategy") {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                format!("{place} に知らない項目 `{unknown}` があります（strategy）"),
            ));
        }
        let Some(strategy) = spec.get("strategy").filter(|v| !v.is_null()) else {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                format!(
                    "{place}.strategy が要ります（{{\"id\", \"version\"}} か {{\"definition\": ...}}）"
                ),
            ));
        };
        let definition = strategies(strategy)
            .map_err(|e| QqlError::new(e.code, format!("{place}.strategy: {}", e.message)))?
            .definition;
        let mut terms = Vec::new();
        if let Some(filter) = definition
            .filter
            .as_deref()
            .filter(|f| !f.trim().is_empty())
        {
            terms.push(format!("({})", filter.trim()));
        }
        if !definition.omits_signal() {
            let threshold = match &definition.entry_threshold {
                qrp_strategy::Threshold::Value(v) => format!("{v}"),
                qrp_strategy::Threshold::Parameter(name) => format!("${name}"),
            };
            terms.push(format!("(({}) >= {threshold})", definition.entry.trim()));
        }
        if terms.is_empty() {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                format!(
                    "{place}.strategy: Filter も Entry の式もない Strategy の Entry は点灯の条件になりません"
                ),
            ));
        }
        let (program, calls) = definition
            .compile_expression(&terms.join(" & "), &[], lookup)
            .map_err(|d| QqlError::new(d[0].code, format!("{place}.strategy: {}", d[0].message)))?;
        out.insert(
            name.clone(),
            EntryRule {
                strategy: strategy.clone(),
                program,
                calls,
            },
        );
    }
    Ok(out)
}

impl Roots<'_> {
    /// `text` as conditions joined with `!`, `&` and `|` ([`Cond`]): split at the operators
    /// outside parentheses (`|` binds loosest, as in the DSL) down to the pieces that do not
    /// name an Entry, which are conditions of the query's own, and to `entry_lit(name)`.
    fn tree(&mut self, place: &str, text: &str) -> Result<Cond, QqlError> {
        let text = text.trim();
        if !text.contains("entry_lit(") {
            return Ok(Cond::Root(self.add(place, text, true, Want::Condition)?));
        }
        for (symbol, or) in [('|', true), ('&', false)] {
            let parts = split_top(text, symbol);
            if parts.len() > 1 {
                let terms = parts
                    .into_iter()
                    .map(|part| self.tree(place, part))
                    .collect::<Result<Vec<_>, _>>()?;
                return Ok(if or {
                    Cond::Or(terms)
                } else {
                    Cond::And(terms)
                });
            }
        }
        if let Some(rest) = text.strip_prefix('!') {
            return Ok(Cond::Not(Box::new(self.tree(place, rest)?)));
        }
        if let Some(inner) = text
            .strip_prefix('(')
            .and_then(|t| t.strip_suffix(')'))
            .filter(|inner| balanced_parens(inner))
        {
            return self.tree(place, inner);
        }
        // The call alone is the Entry's root; inside anything else it is refused (`add`).
        Ok(Cond::Root(self.add(place, text, true, Want::Condition)?))
    }
}

/// `text` split at the `symbol`s outside parentheses.
fn split_top(text: &str, symbol: char) -> Vec<&str> {
    let mut terms = Vec::new();
    let (mut depth, mut start) = (0_i32, 0);
    for (at, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            c if c == symbol && depth == 0 => {
                terms.push(&text[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    terms.push(&text[start..]);
    terms
}

/// `entry_lit(name)` or `!entry_lit(name)` (parentheses around either allowed), as the name and
/// whether it is negated.
fn entry_term(term: &str) -> Option<(String, bool)> {
    let mut text = term.trim();
    let mut negated = false;
    loop {
        if let Some(rest) = text.strip_prefix('!') {
            negated = !negated;
            text = rest.trim();
        } else if let Some(inner) = text
            .strip_prefix('(')
            .and_then(|t| t.strip_suffix(')'))
            .filter(|inner| balanced_parens(inner))
        {
            text = inner.trim();
        } else {
            break;
        }
    }
    let name = text.strip_prefix("entry_lit(")?.strip_suffix(')')?.trim();
    valid_name(name).then(|| (name.to_owned(), negated))
}

/// Whether the parentheses of `text` never close more than they opened and end even.
fn balanced_parens(text: &str) -> bool {
    let mut depth = 0_i32;
    for c in text.chars() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

/// The terms of `text` separated by a `&` outside any parentheses.
fn and_terms(text: &str) -> Vec<&str> {
    let mut terms = Vec::new();
    let (mut depth, mut start) = (0_i32, 0);
    for (at, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            '&' if depth == 0 => {
                terms.push(&text[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    terms.push(&text[start..]);
    terms
}

/// The exits of a query (`exits`): name → `{declarations?, exit, exit1?, horizon, lots?,
/// commission_rate?, slippage_bps?}`.
/// The declarations are a Strategy's shared declarations (`import`, `$parameter` and
/// `snapshot` lines), by default the primary bar imported under the inputs' alias.
fn exit_texts(
    value: &Value,
    primary: &str,
    restriction: qrp_dsl::Restriction,
    strategies: &StrategyResolver,
) -> Result<BTreeMap<String, ExitText>, QqlError> {
    let map = match value {
        Value::Null => return Ok(BTreeMap::new()),
        Value::Object(map) => map,
        _ => {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                "exits は名前から出口（{\"exit\": ..., \"horizon\": ...}）へのobjectです",
            ));
        }
    };
    let mut out = BTreeMap::new();
    for (name, spec) in map {
        let place = format!("exits.{name}");
        if !valid_name(name) {
            return Err(invalid(
                "QQL_INVALID_NAME",
                format!("出口の名前 `{name}` は英字か_で始まる英数字と_です"),
            ));
        }
        let Value::Object(spec) = spec else {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                format!("{place} はobjectです"),
            ));
        };
        if let Some(unknown) = spec.keys().find(|k| !EXIT_FIELDS.contains(&k.as_str())) {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                format!(
                    "{place} に知らない項目 `{unknown}` があります（{}）",
                    EXIT_FIELDS.join(", ")
                ),
            ));
        }
        let strategy = match spec.get("strategy") {
            None | Some(Value::Null) => None,
            Some(strategy) => Some(strategy),
        };
        if strategy.is_some()
            && let Some(field) = ["declarations", "exit", "exit_held", "exit1"]
                .into_iter()
                .find(|f| spec.get(*f).is_some_and(|v| !v.is_null()))
        {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                format!(
                    "{place}: strategy を書いたら {field} は書けません（Strategy の Exit をそのまま使います）"
                ),
            ));
        }
        let resolved = strategy
            .map(|strategy| exit_of_strategy(&place, strategy, strategies))
            .transpose()?;
        let text = |field: &str, required: bool| -> Result<Option<String>, QqlError> {
            if resolved.is_some() && field != "horizon" {
                return Ok(None);
            }
            match spec.get(field).unwrap_or(&Value::Null) {
                Value::Null if !required => Ok(None),
                Value::String(s) if !s.trim().is_empty() => Ok(Some(s.trim().to_owned())),
                _ => Err(invalid(
                    "QQL_INVALID_QUERY",
                    format!("{place}.{field} は空でない文字列です"),
                )),
            }
        };
        let horizon = match spec.get("horizon").and_then(Value::as_u64) {
            Some(h) if (2..=MAX_HORIZON as u64).contains(&h) => h as usize,
            _ => {
                return Err(invalid(
                    "QQL_INVALID_QUERY",
                    format!(
                        "{place}.horizon は2以上{MAX_HORIZON}以下の整数です（売りが約定してよい最後の日。判断日から数えた観測市場日）"
                    ),
                ));
            }
        };
        let lots = match spec.get("lots") {
            None | Some(Value::Null) => DEFAULT_LOTS,
            Some(v) => match v.as_u64() {
                Some(n) if (1..=MAX_LOTS).contains(&n) => n,
                _ => {
                    return Err(invalid(
                        "QQL_INVALID_QUERY",
                        format!("{place}.lots は1以上{MAX_LOTS}以下の整数です"),
                    ));
                }
            },
        };
        let cost = |field: &str, below: f64, label: &str| -> Result<Option<f64>, QqlError> {
            match spec.get(field) {
                None | Some(Value::Null) => Ok(None),
                Some(v) => match v.as_f64() {
                    Some(x) if (0.0..below).contains(&x) => Ok(Some(x)),
                    _ => Err(invalid(
                        "QQL_INVALID_QUERY",
                        format!("{place}.{field} は{label}（0以上{below}未満の数値）です"),
                    )),
                },
            }
        };
        let commission = cost("commission_rate", 1.0, "手数料率")?;
        let slippage = cost("slippage_bps", 10_000.0, "slippage の bps")?;
        // No costs written as zero are none: the same canonical query and id.
        let costs = (commission.unwrap_or(0.0), slippage.unwrap_or(0.0));
        let costs = (costs != (0.0, 0.0)).then_some(costs);
        let (declarations, exit, exit_held, exit1) = match resolved {
            Some(texts) => texts,
            None => {
                let held = text("exit_held", false)?;
                (
                    text("declarations", false)?
                        // The exits are evaluated with the search's roots: the same universe.
                        .unwrap_or_else(|| {
                            format!(
                                "import primary jquants.equity.daily as {primary}{}",
                                restriction
                                    .text()
                                    .map(|clauses| format!(" {clauses}"))
                                    .unwrap_or_default()
                            )
                        }),
                    // `exit` may be left out when an `exit_held` is written.
                    text("exit", held.is_none())?.unwrap_or_default(),
                    held,
                    text("exit1", false)?,
                )
            }
        };
        out.insert(
            name.clone(),
            ExitText {
                strategy: strategy.cloned(),
                declarations,
                exit,
                exit_held,
                exit1,
                horizon,
                lots,
                costs,
            },
        );
    }
    Ok(out)
}

/// The saved Strategy an exit is read from, by the resolver of the caller.
pub type StrategyResolver<'a> = dyn Fn(&Value) -> Result<crate::portfolio::Resolved, QqlError> + 'a;

/// The declarations, Exit and exit1 of the Strategy `strategy` (`{"id", "version"}` or
/// `{"definition": {...}}`, as `portfolio` writes it). `exit_return` sells by the Exit and
/// exit1 alone, and exit1 sells half: a Strategy that sells otherwise (an `exit_signal`, an
/// `exit1_ratio` other than a half, stages after the first) is refused.
fn exit_of_strategy(
    place: &str,
    strategy: &Value,
    strategies: &StrategyResolver,
) -> Result<(String, String, Option<String>, Option<String>), QqlError> {
    let definition = strategies(strategy)
        .map_err(|e| QqlError::new(e.code, format!("{place}.strategy: {}", e.message)))?
        .definition;
    if definition.exit_signal.is_some() || definition.exit_threshold.is_some() {
        return Err(invalid(
            "QQL_INVALID_QUERY",
            format!(
                "{place}.strategy: exit_signal のある Strategy は出口にできません（exit_return は Exit と exit1 だけで売ります）"
            ),
        ));
    }
    if definition.exit1_ratio.is_some_and(|r| r != 0.5) {
        return Err(invalid(
            "QQL_INVALID_QUERY",
            format!(
                "{place}.strategy: exit1_ratio が半分でない Strategy は出口にできません（exit_return の exit1 は半分を売ります）"
            ),
        ));
    }
    if !definition.exit_more_ratios.is_empty() {
        return Err(invalid(
            "QQL_INVALID_QUERY",
            format!(
                "{place}.strategy: exit2〜exit4（2段目以降）のある Strategy は出口にできません。exit_return は1段目の exit1 までしか売らず、2段目以降を売る Preview とは値が違ってしまうためです。段のある出口の成績は Preview（portfolio・instruments の strategy）で見てください。段のない出口で比べるなら、段のない Strategy を使うか、declarations・exit_held・exit1 を式で書いてください（その出口は1段の出口として追います）"
            ),
        ));
    }
    Ok((
        definition.declarations,
        definition.exit,
        definition.exit_held,
        definition.exit1,
    ))
}

/// Expands every `let` into DSL text without `let` names, refusing cycles.
pub(crate) fn expand_lets(
    lets: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, QqlError> {
    fn visit(
        name: &str,
        lets: &BTreeMap<String, String>,
        done: &mut BTreeMap<String, String>,
        path: &mut Vec<String>,
    ) -> Result<(), QqlError> {
        if done.contains_key(name) {
            return Ok(());
        }
        if path.iter().any(|p| p == name) {
            path.push(name.to_owned());
            return Err(invalid(
                "QQL_LET_CYCLE",
                format!("let が循環しています: {}", path.join(" → ")),
            ));
        }
        path.push(name.to_owned());
        let text = &lets[name];
        for reference in let_references(text, lets) {
            visit(reference, lets, done, path)?;
        }
        path.pop();
        let expanded = substitute(text, done);
        done.insert(name.to_owned(), expanded);
        Ok(())
    }
    let mut done = BTreeMap::new();
    for name in lets.keys() {
        visit(name, lets, &mut done, &mut Vec::new())?;
    }
    Ok(done)
}

/// Checks and compiles a search request.
pub fn compile(query: &Value, lookup: &dyn FeatureLookup) -> Result<Search, QqlError> {
    compile_with(query, lookup, &|_| {
        Err(invalid(
            "QQL_INVALID_QUERY",
            "この呼び出しでは保存済みのStrategyを引けません",
        ))
    })
}

/// [`compile`] with `strategies` to read the Strategy an exit names (`exits.<name>.strategy`).
pub fn compile_with(
    query: &Value,
    lookup: &dyn FeatureLookup,
    strategies: &StrategyResolver,
) -> Result<Search, QqlError> {
    let Some(template) = crate::template::expand(query)? else {
        return compile_search(query, lookup, strategies);
    };
    let mut search = compile_search(&template.search, lookup, strategies)?;
    let expanded = std::mem::take(&mut search.canonical);
    let canonical = template.canonical(&expanded);
    search.id = hex(&Sha256::digest(canonical.to_string().as_bytes()));
    search.canonical = canonical;
    search.expanded = Some(expanded);
    Ok(search)
}

fn compile_search(
    query: &Value,
    lookup: &dyn FeatureLookup,
    strategies: &StrategyResolver,
) -> Result<Search, QqlError> {
    let Value::Object(map) = query else {
        return Err(invalid("QQL_INVALID_QUERY", "問い合わせはobjectです"));
    };
    if let Some(unknown) = map.keys().find(|k| !FIELDS.contains(&k.as_str())) {
        return Err(invalid(
            "QQL_INVALID_QUERY",
            format!(
                "知らない項目 `{unknown}` があります（{}）",
                FIELDS.join(", ")
            ),
        ));
    }
    let field = |name: &str| map.get(name).unwrap_or(&Value::Null);
    match field("kind") {
        Value::String(kind) if kind == "search" => {}
        _ => {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                "kind は \"search\"、\"feature\"、\"condition\"、\"portfolio\" のどれかです",
            ));
        }
    }
    let period = field("period");
    let (from, to) = (
        day(&period["from"], "period.from")?,
        day(&period["to"], "period.to")?,
    );
    if from > to {
        return Err(invalid(
            "INVALID_RANGE",
            "period.from は period.to 以前にします",
        ));
    }
    let codes = codes(field("codes"))?;
    let dates = match field("dates") {
        Value::Null => None,
        Value::Array(items) if !items.is_empty() && items.len() <= MAX_LISTED => {
            let mut out = Vec::with_capacity(items.len());
            for (k, item) in items.iter().enumerate() {
                let d = day(item, &format!("dates[{k}]"))?;
                if d < from || d > to {
                    return Err(invalid(
                        "QQL_INVALID_QUERY",
                        format!("dates[{k}] の {d} は period の外です"),
                    ));
                }
                out.push(d);
            }
            out.sort_unstable();
            out.dedup();
            Some(out)
        }
        _ => {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                format!("dates は1〜{MAX_LISTED}個の日付（\"YYYY-MM-DD\"）の配列です"),
            ));
        }
    };
    let universe = match field("universe") {
        Value::Null => UniverseKind::All,
        Value::String(u) if u == "all" => UniverseKind::All,
        Value::String(u) if u == "in_budget" => UniverseKind::InBudget,
        _ => {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                "universe は \"all\" か \"in_budget\" です",
            ));
        }
    };
    let inputs = match field("inputs") {
        Value::Null => DEFAULT_INPUTS.to_owned(),
        Value::String(s) if !s.trim().is_empty() => qrp_dsl::normalize_inputs(s.trim()),
        _ => {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                "inputs はinput宣言の文字列です",
            ));
        }
    };
    if let Some(line) = inputs
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && l.split_whitespace().next() != Some("input"))
    {
        return Err(invalid(
            "QQL_INVALID_QUERY",
            format!("inputs にはinput宣言だけを書けます（`{line}`）"),
        ));
    }
    let primary = primary_bar_alias(&inputs).ok_or_else(|| {
        invalid(
            "QQL_INVALID_QUERY",
            "inputs に `input primary <alias>: equity_bar` が必要です",
        )
    })?;
    let alias_names = aliases(&inputs);
    let lets = strings(field("let"), "let")?;
    let measure_texts = strings(field("measure"), "measure")?;
    let entry_rules = entry_rules(field("entries"), lookup, strategies)?;
    let exit_texts = exit_texts(
        field("exits"),
        &primary,
        qrp_dsl::input_restriction(&inputs),
        strategies,
    )?;
    let exit_of = |name: &str| {
        exit_texts
            .keys()
            .position(|n| n == name)
            .map(|k| (k, exit_texts[name].horizon))
    };
    let mut measures_by_name = BTreeMap::new();
    for (name, text) in &measure_texts {
        measures_by_name.insert(name.clone(), parse_measure(text, &exit_of)?);
    }
    for name in lets.keys().chain(measure_texts.keys()) {
        if !valid_name(name) {
            return Err(invalid(
                "QQL_INVALID_NAME",
                format!("列の名前 `{name}` は英字か_で始まる英数字と_です"),
            ));
        }
        if RESERVED.contains(&name.as_str()) || alias_names.iter().any(|a| a == name) {
            return Err(invalid(
                "QQL_INVALID_NAME",
                format!("列の名前 `{name}` は使えません（date、code と入力のaliasは予約）"),
            ));
        }
    }
    if let Some(name) = lets.keys().find(|n| measure_texts.contains_key(*n)) {
        return Err(invalid(
            "QQL_INVALID_NAME",
            format!("`{name}` が let と measure の両方にあります"),
        ));
    }
    for (name, text) in &lets {
        reject_lookahead(text, &format!("let `{name}`"), &measures_by_name)?;
    }
    let where_text = match field("where") {
        Value::Null => None,
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        _ => return Err(invalid("QQL_INVALID_QUERY", "where は条件式の文字列です")),
    };
    if let Some(text) = &where_text {
        reject_lookahead(text, "where", &measures_by_name)?;
    }
    let expanded = expand_lets(&lets)?;
    let mut roots = Roots {
        inputs: inputs.clone(),
        roots: Vec::new(),
        seen: BTreeMap::new(),
        lookup,
        features: Vec::new(),
        entries: BTreeMap::new(),
    };
    // The Entries' conditions are roots of their own, under their Strategies' declarations.
    let mut entry_roots = BTreeMap::new();
    for (name, rule) in &entry_rules {
        for call in &rule.calls {
            let used =
                json!({"name": call.name, "feature_id": call.feature_id, "version": call.version});
            if !roots.features.contains(&used) {
                roots.features.push(used);
            }
        }
        let k = roots.add_program(
            &format!("entries.{name}"),
            rule.program.clone(),
            true,
            Want::Condition,
        )?;
        entry_roots.insert(name.clone(), k);
    }
    roots.entries.clone_from(&entry_roots);
    let entry_root = |name: &str, place: &str| -> Result<usize, QqlError> {
        entry_roots.get(name).copied().ok_or_else(|| {
            invalid(
                "QQL_INVALID_QUERY",
                format!("{place}: entry_lit({name}) の Entry `{name}` が entries にありません"),
            )
        })
    };
    let mut names = Vec::new();
    let mut columns = Vec::new();
    // Whether each column holds a condition (a let whose value is a Condition).
    let mut conditions = Vec::new();
    let mut trees = Vec::new();
    for (name, text) in &expanded {
        let place = format!("let `{name}`");
        names.push(name.clone());
        // A let that is `entry_lit(name)` alone is the Entry's condition itself (`Roots::add`);
        // one that joins Entries with other conditions is a tree of them.
        if text.contains("entry_lit(") && !matches!(entry_term(text), Some((_, false))) {
            trees.push(roots.tree(&place, text)?);
            columns.push(Column::Tree(trees.len() - 1));
            conditions.push(true);
            continue;
        }
        let k = roots.add(&place, text, true, Want::Value)?;
        columns.push(Column::Let(k));
        conditions.push(roots.roots[k].program.output_type().kind == Kind::Condition);
    }
    let measures: Vec<Measure> = measures_by_name.values().copied().collect();
    for (m, name) in measures_by_name.keys().enumerate() {
        names.push(name.clone());
        columns.push(Column::Measure(m));
        conditions.push(false);
    }
    // The `entry_lit` terms of `where` select by their own roots; the rest is its DSL.
    let mut entry_where = Vec::new();
    let mut where_trees = Vec::new();
    let filter = match &where_text {
        Some(text) => {
            let text = substitute(text, &expanded);
            let mut rest = Vec::new();
            // An Entry joined with `|` at the top makes the whole of `where` one tree (`|`
            // binds looser than `&`).
            let terms = if text.contains("entry_lit(") && split_top(&text, '|').len() > 1 {
                vec![text.as_str()]
            } else {
                and_terms(&text)
            };
            for term in terms {
                match entry_term(term) {
                    Some((entry, negated)) => {
                        entry_where.push((entry_root(&entry, "where")?, negated));
                    }
                    None if term.contains("entry_lit(") => {
                        trees.push(roots.tree("where", term)?);
                        where_trees.push(trees.len() - 1);
                    }
                    None => rest.push(term.trim()),
                }
            }
            if rest.is_empty() {
                None
            } else {
                Some(roots.add("where", &rest.join(" & "), true, Want::Condition)?)
            }
        }
        None => None,
    };
    let sample_value = field("sample_matched");
    let sample_canonical;
    let mut sample_by: [Option<GroupKey>; MAX_STRATA] = [None; MAX_STRATA];
    let mut sample = match sample_value {
        Value::Null => {
            sample_canonical = Value::Null;
            None
        }
        Value::Object(spec) => {
            if let Some(unknown) = spec
                .keys()
                .find(|k| !["pool", "seeds", "seed", "by"].contains(&k.as_str()))
            {
                return Err(invalid(
                    "QQL_INVALID_QUERY",
                    format!(
                        "sample_matched に知らない項目 `{unknown}` があります（pool, seeds, seed, by）"
                    ),
                ));
            }
            let pool_text = match spec.get("pool").unwrap_or(&Value::Null) {
                Value::Null => None,
                Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
                _ => {
                    return Err(invalid(
                        "QQL_INVALID_QUERY",
                        "sample_matched.pool は条件式の文字列です",
                    ));
                }
            };
            if let Some(text) = &pool_text {
                reject_lookahead(text, "sample_matched.pool", &measures_by_name)?;
            }
            let seeds = match spec.get("seeds") {
                None | Some(Value::Null) => DEFAULT_SEEDS,
                Some(v) => match v.as_u64() {
                    Some(n) if (2..=MAX_SEEDS as u64).contains(&n) => n as usize,
                    _ => {
                        return Err(invalid(
                            "QQL_INVALID_QUERY",
                            format!("sample_matched.seeds は2以上{MAX_SEEDS}以下の整数です"),
                        ));
                    }
                },
            };
            let seed = match spec.get("seed") {
                None | Some(Value::Null) => 0,
                Some(v) => v.as_u64().ok_or_else(|| {
                    invalid("QQL_INVALID_QUERY", "sample_matched.seed は0以上の整数です")
                })?,
            };
            let pool = match &pool_text {
                Some(text) => Some(roots.add(
                    "sample_matched.pool",
                    &substitute(text, &expanded),
                    true,
                    Want::Condition,
                )?),
                None => None,
            };
            let by_texts = match spec.get("by") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(items)) => items
                    .iter()
                    .map(|v| v.as_str().map(|t| t.trim().to_owned()))
                    .collect::<Option<Vec<String>>>()
                    .filter(|t| (1..=MAX_STRATA).contains(&t.len()))
                    .ok_or_else(|| {
                        invalid(
                            "QQL_INVALID_QUERY",
                            format!("sample_matched.by は{MAX_STRATA}個までのキー（regime・bucket・sector）の配列です"),
                        )
                    })?,
                Some(_) => {
                    return Err(invalid(
                        "QQL_INVALID_QUERY",
                        format!("sample_matched.by は{MAX_STRATA}個までのキー（regime・bucket・sector）の配列です"),
                    ));
                }
            };
            if by_texts.len() == 2 && by_texts[0] == by_texts[1] {
                return Err(invalid(
                    "QQL_INVALID_GROUP_BY",
                    "sample_matched.by に同じキーが2回あります",
                ));
            }
            for (k, text) in by_texts.iter().enumerate() {
                let place = format!("sample_matched.by `{text}`");
                reject_lookahead(text, &place, &measures_by_name)?;
                let spec = parse_key(text)?;
                if !matches!(
                    spec,
                    KeySpec::Regime(_) | KeySpec::Bucket(..) | KeySpec::Sector(_)
                ) {
                    return Err(invalid(
                        "QQL_INVALID_GROUP_BY",
                        format!(
                            "{place}: regime(条件式)、bucket(式, k)、sector(業種の入力) のどれかで書きます（銘柄ごとに決まるキーだけ）"
                        ),
                    ));
                }
                if matches!(spec, KeySpec::Bucket(_, _, true)) {
                    return Err(invalid(
                        "QQL_INVALID_GROUP_BY",
                        format!(
                            "{place}: bucket の full は group_by だけで使えます（層は母集団の全行で分けます）"
                        ),
                    ));
                }
                sample_by[k] = Some(group_key(spec, &place, &expanded, &mut roots)?);
            }
            sample_canonical = if by_texts.is_empty() {
                json!({"pool": pool_text, "seeds": seeds, "seed": seed})
            } else {
                json!({"pool": pool_text, "seeds": seeds, "seed": seed, "by": by_texts})
            };
            Some(Sample {
                pool,
                seeds,
                seed,
                draws: false,
                pooled: false,
            })
        }
        _ => {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                "sample_matched は {\"pool\"?, \"seeds\"?, \"seed\"?} のobjectです",
            ));
        }
    };
    let column_of = |name: &str| {
        let c = names.iter().position(|n| n == name)?;
        Some((c, conditions[c]))
    };
    let context = TableContext {
        expanded: &expanded,
        measures: &measures_by_name,
        column_of: &column_of,
        names: &names,
        sample: sample.is_some(),
        strata: sample_by.iter().flatten().count(),
    };
    let own = TableText {
        name: String::new(),
        group_by: field("group_by"),
        agg: field("agg"),
        having: field("having"),
        order_by: field("order_by"),
        limit: field("limit"),
        offset: field("offset"),
    };
    let (main, main_canonical) = table(&own, &context, &mut roots)?;
    let mut tables = vec![main];
    let mut table_canonicals = Vec::new();
    match field("tables") {
        Value::Null => {}
        Value::Array(items) if !items.is_empty() && items.len() <= MAX_TABLES => {
            if !tables[0].grouped() {
                return Err(invalid(
                    "QQL_INVALID_QUERY",
                    "tables は集計（agg）のある検索にだけ書けます",
                ));
            }
            for (k, item) in items.iter().enumerate() {
                let Value::Object(spec) = item else {
                    return Err(invalid(
                        "QQL_INVALID_QUERY",
                        format!("tables[{k}] はobjectです"),
                    ));
                };
                if let Some(unknown) = spec.keys().find(|f| !TABLE_FIELDS.contains(&f.as_str())) {
                    return Err(invalid(
                        "QQL_INVALID_QUERY",
                        format!(
                            "tables[{k}] に知らない項目 `{unknown}` があります（{}）",
                            TABLE_FIELDS.join(", ")
                        ),
                    ));
                }
                let name = match spec.get("name") {
                    Some(Value::String(n)) if valid_name(n) => n.clone(),
                    _ => {
                        return Err(invalid(
                            "QQL_INVALID_NAME",
                            format!("tables[{k}].name は英字か_で始まる英数字と_です"),
                        ));
                    }
                };
                if tables.iter().any(|t| t.name == name) {
                    return Err(invalid(
                        "QQL_INVALID_NAME",
                        format!("tables の名前 `{name}` が2回あります"),
                    ));
                }
                let text = TableText {
                    name,
                    group_by: spec.get("group_by").unwrap_or(&Value::Null),
                    agg: spec.get("agg").unwrap_or(&Value::Null),
                    having: spec.get("having").unwrap_or(&Value::Null),
                    order_by: spec.get("order_by").unwrap_or(&Value::Null),
                    limit: spec.get("limit").unwrap_or(&Value::Null),
                    offset: spec.get("offset").unwrap_or(&Value::Null),
                };
                let (t, canonical) = table(&text, &context, &mut roots)?;
                if !t.grouped() {
                    return Err(invalid(
                        "QQL_INVALID_QUERY",
                        format!("tables[{k}] に agg が必要です"),
                    ));
                }
                tables.push(t);
                table_canonicals.push(Value::Object(canonical));
            }
        }
        _ => {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                format!(
                    "tables は1〜{MAX_TABLES}個の表（{{\"name\", \"group_by\", \"agg\", ...}}）の配列です"
                ),
            ));
        }
    }
    let aggs = || tables.iter().flat_map(|t| &t.aggs);
    if let Some(sample) = &mut sample {
        sample.draws = aggs().any(Agg::matched);
        sample.pooled = aggs().any(Agg::pooled);
        if sample.pooled && sample_by[0].is_some() {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                "sample_matched.by と pool・daily_excess は一緒に使えません（by は matched の引き方を層ごとにします）",
            ));
        }
        if !sample.draws && !sample.pooled {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                "sample_matched を読む集計（matched、pool、daily_excess）がありません",
            ));
        }
    }
    let open = roots.add(
        "measure",
        &format!("{primary}.adj_open"),
        false,
        Want::Value,
    )?;
    let close = roots.add(
        "measure",
        &format!("{primary}.adj_close"),
        false,
        Want::Value,
    )?;
    let raw_close = if universe == UniverseKind::InBudget || !exit_texts.is_empty() {
        Some(roots.add("universe", &format!("{primary}.close"), false, Want::Value)?)
    } else {
        None
    };
    let mut exits = Vec::new();
    let mut notes: Vec<Value> = Vec::new();
    for (name, text) in &exit_texts {
        let place = format!("exits.{name}");
        let rule = ExitRule::compile(
            &text.declarations,
            &text.exit,
            text.exit_held.as_deref(),
            text.exit1.as_deref(),
            &[],
            lookup,
        )
        .map_err(|found| {
            let d = &found[0];
            let role = d.role.map_or("declarations", |r| r.code());
            QqlError::new(
                d.diagnostic.code,
                format!("{place}.{role}: {}", d.diagnostic.message),
            )
        })?;
        // A branch that no stage can meet (a stage of 2 or more, or 1 in exit1 or without an
        // exit1) never holds: refused as the Strategy with stages is, instead of a value with the
        // branch silently missing. The Strategy's own texts are read the same way.
        if let Some(error) = exit_notes::refusal(
            name,
            text.strategy.is_some(),
            &rule,
            text.horizon,
            text.lots,
        ) {
            return Err(error);
        }
        notes.extend(exit_notes::notes(name, &rule, text.horizon, text.lots));
        let mut columns = Vec::new();
        for program in rule.columns() {
            columns.push(roots.add_program(&place, program.clone(), false, Want::Any)?);
        }
        exits.push(Exit {
            name: name.clone(),
            rule,
            horizon: text.horizon,
            lots: text.lots,
            keep: text.keep(),
            fill: text.fill(),
            slippage_bps: text.costs.map_or(0.0, |(_, slippage)| slippage),
            columns,
        });
    }
    let prices = match (exits.is_empty(), raw_close) {
        (false, Some(raw_close)) => Some(Prices {
            open,
            high: roots.add("exits", &format!("{primary}.adj_high"), false, Want::Value)?,
            // Only when an exit reads the lowest low (a text match: a snapshot of that name
            // reads it for nothing).
            low: if exit_texts.iter().any(|(_, t)| t.reads("low_since_entry"))
                || measures
                    .iter()
                    .any(|m| matches!(m, Measure::ExitPeak(..) | Measure::ExitTrough(..)))
            {
                Some(roots.add("exits", &format!("{primary}.adj_low"), false, Want::Value)?)
            } else {
                None
            },
            close,
            raw_close,
            raw_open: roots.add("exits", &format!("{primary}.open"), false, Want::Value)?,
            limit_low: roots.add("exits", &format!("{primary}.adj_low"), false, Want::Value)?,
            factor: roots.add(
                "exits",
                &format!("{primary}.adjustment_factor"),
                false,
                Want::Value,
            )?,
            raw_high: if exits.iter().any(|e| e.rule.reads_high()) {
                Some(roots.add("exits", &format!("{primary}.high"), false, Want::Value)?)
            } else {
                None
            },
            raw_low: if exits.iter().any(|e| e.rule.reads_low()) {
                Some(roots.add("exits", &format!("{primary}.low"), false, Want::Value)?)
            } else {
                None
            },
        }),
        _ => None,
    };
    let high = if measures
        .iter()
        .any(|m| matches!(m, Measure::FwdMax(..) | Measure::FwdDaysToMax(_)))
    {
        match &prices {
            Some(p) => Some(p.high),
            None => Some(roots.add(
                "measure",
                &format!("{primary}.adj_high"),
                false,
                Want::Value,
            )?),
        }
    } else {
        None
    };
    let low = if measures
        .iter()
        .any(|m| matches!(m, Measure::FwdMin(_) | Measure::FwdMinClose(_)))
    {
        match prices.as_ref().and_then(|p| p.low) {
            Some(low) => Some(low),
            None => {
                Some(roots.add("measure", &format!("{primary}.adj_low"), false, Want::Value)?)
            }
        }
    } else {
        None
    };
    let mut search = Search {
        from,
        to,
        universe,
        canonical: Value::Null,
        id: String::new(),
        expanded: None,
        features: roots.features,
        roots: roots.roots,
        names,
        columns,
        measures,
        filter,
        entry_where,
        trees,
        where_trees,
        entry_roots: entry_roots.into_iter().collect(),
        tables,
        open,
        close,
        raw_close,
        high,
        low,
        exits,
        exit_notes: notes,
        prices,
        sample,
        by: sample_by,
        codes: codes.clone(),
        dates: dates.clone(),
    };
    drop_unread_lets(&mut search);
    if !search.grouped() && !search.measures.is_empty() {
        return Err(invalid(
            "QQL_LOOKAHEAD",
            "measureの列はaggでだけ読めます。aggのない明細にはmeasureを書けません",
        ));
    }
    let mut canonical = Map::new();
    canonical.insert("kind".into(), json!("search"));
    canonical.insert(
        "period".into(),
        json!({"from": from.to_string(), "to": to.to_string()}),
    );
    canonical.insert(
        "universe".into(),
        json!(match universe {
            UniverseKind::All => "all",
            UniverseKind::InBudget => "in_budget",
        }),
    );
    // Written only when given, so that the ids of the queries without them stay.
    if let Some(codes) = &codes {
        canonical.insert("codes".into(), json!(codes));
    }
    if let Some(dates) = &dates {
        let dates: Vec<String> = dates.iter().map(Date::to_string).collect();
        canonical.insert("dates".into(), json!(dates));
    }
    canonical.insert("inputs".into(), json!(inputs));
    canonical.insert("let".into(), json!(lets));
    canonical.insert("where".into(), json!(where_text));
    // The parts added after the first queries were saved are written only when given, so
    // that the ids of those queries stay.
    if !entry_rules.is_empty() {
        canonical.insert(
            "entries".into(),
            Value::Object(
                entry_rules
                    .iter()
                    .map(|(name, rule)| (name.clone(), json!({"strategy": rule.strategy})))
                    .collect(),
            ),
        );
    }
    if !exit_texts.is_empty() {
        canonical.insert(
            "exits".into(),
            Value::Object(
                exit_texts
                    .iter()
                    .map(|(name, text)| (name.clone(), text.canonical()))
                    .collect(),
            ),
        );
    }
    canonical.insert("measure".into(), json!(measure_texts));
    if !sample_canonical.is_null() {
        canonical.insert("sample_matched".into(), sample_canonical);
    }
    for (k, v) in main_canonical {
        canonical.insert(k, v);
    }
    if !table_canonicals.is_empty() {
        canonical.insert("tables".into(), Value::Array(table_canonicals));
    }
    let canonical = Value::Object(canonical);
    search.id = hex(&Sha256::digest(canonical.to_string().as_bytes()));
    search.canonical = canonical;
    Ok(search)
}

/// Drops the roots of the `let` columns that no table reads (when every table aggregates),
/// so that they are not evaluated: such a let costs nothing, and its warm-up does not refuse
/// the search (`DSL_INSUFFICIENT_HISTORY`). Its text is still checked, and stays in the
/// canonical query.
fn drop_unread_lets(search: &mut Search) {
    if search.tables.iter().any(|t| !t.grouped()) {
        return;
    }
    let mut read = BTreeSet::new();
    for agg in search.tables.iter().flat_map(|t| &t.aggs) {
        agg.columns(&mut read);
    }
    let mut kept = vec![false; search.roots.len()];
    let mut keep = |k: usize| kept[k] = true;
    for (c, column) in search.columns.iter().enumerate() {
        if let Column::Let(k) = column
            && read.contains(&c)
        {
            keep(*k);
        }
    }
    for (c, column) in search.columns.iter().enumerate() {
        if let Column::Tree(t) = column
            && read.contains(&c)
        {
            search.trees[*t].roots().into_iter().for_each(&mut keep);
        }
    }
    for &t in &search.where_trees {
        search.trees[t].roots().into_iter().for_each(&mut keep);
    }
    search.filter.into_iter().for_each(&mut keep);
    search.entry_where.iter().for_each(|(k, _)| keep(*k));
    search.entry_roots.iter().for_each(|(_, k)| keep(*k));
    search
        .sample
        .and_then(|s| s.pool)
        .into_iter()
        .for_each(&mut keep);
    for key in search
        .by
        .iter()
        .flatten()
        .chain(search.tables.iter().flat_map(|t| &t.keys))
    {
        if let GroupKey::Regime(k)
        | GroupKey::Bucket(k, ..)
        | GroupKey::Sector(k)
        | GroupKey::Key(k) = key
        {
            keep(*k);
        }
    }
    keep(search.open);
    keep(search.close);
    search.raw_close.into_iter().for_each(&mut keep);
    search.high.into_iter().for_each(&mut keep);
    search.low.into_iter().for_each(&mut keep);
    search
        .exits
        .iter()
        .flat_map(|e| &e.columns)
        .copied()
        .for_each(&mut keep);
    if let Some(p) = search.prices {
        [
            p.open,
            p.high,
            p.close,
            p.raw_close,
            p.raw_open,
            p.limit_low,
            p.factor,
        ]
        .into_iter()
        .chain(p.low)
        .chain(p.raw_high)
        .chain(p.raw_low)
        .for_each(&mut keep);
    }
    if kept.iter().all(|&k| k) {
        return;
    }
    let mut to = vec![usize::MAX; kept.len()];
    let mut next = 0;
    for (k, &kept) in kept.iter().enumerate() {
        if kept {
            to[k] = next;
            next += 1;
        }
    }
    let mut k = 0;
    search.roots.retain(|_| {
        k += 1;
        kept[k - 1]
    });
    for (c, column) in search.columns.iter_mut().enumerate() {
        if let Column::Let(k) = *column {
            *column = if read.contains(&c) {
                Column::Let(to[k])
            } else {
                Column::Unread
            };
        }
    }
    // A tree no table reads keeps its place and is not evaluated; the others are renumbered.
    let read_trees: BTreeSet<usize> = search
        .columns
        .iter()
        .enumerate()
        .filter_map(|(c, column)| match column {
            Column::Tree(t) if read.contains(&c) => Some(*t),
            _ => None,
        })
        .chain(search.where_trees.iter().copied())
        .collect();
    for (c, column) in search.columns.iter_mut().enumerate() {
        if matches!(column, Column::Tree(_)) && !read.contains(&c) {
            *column = Column::Unread;
        }
    }
    for (t, tree) in search.trees.iter_mut().enumerate() {
        if read_trees.contains(&t) {
            tree.roots_mut(&mut |k| *k = to[*k]);
        }
    }
    let map = |k: &mut usize| *k = to[*k];
    search.filter.iter_mut().for_each(map);
    search.entry_where.iter_mut().for_each(|(k, _)| map(k));
    search.entry_roots.iter_mut().for_each(|(_, k)| map(k));
    if let Some(sample) = &mut search.sample {
        sample.pool.iter_mut().for_each(map);
    }
    for key in search.by.iter_mut().flatten() {
        if let GroupKey::Regime(k)
        | GroupKey::Bucket(k, ..)
        | GroupKey::Sector(k)
        | GroupKey::Key(k) = key
        {
            map(k);
        }
    }
    for key in search.tables.iter_mut().flat_map(|t| &mut t.keys) {
        if let GroupKey::Regime(k)
        | GroupKey::Bucket(k, ..)
        | GroupKey::Sector(k)
        | GroupKey::Key(k) = key
        {
            map(k);
        }
    }
    map(&mut search.open);
    map(&mut search.close);
    search.raw_close.iter_mut().for_each(map);
    search.high.iter_mut().for_each(map);
    search.low.iter_mut().for_each(map);
    search
        .exits
        .iter_mut()
        .flat_map(|e| &mut e.columns)
        .for_each(map);
    if let Some(p) = &mut search.prices {
        [
            &mut p.open,
            &mut p.high,
            &mut p.close,
            &mut p.raw_close,
            &mut p.raw_open,
            &mut p.limit_low,
            &mut p.factor,
        ]
        .into_iter()
        .chain(p.low.as_mut())
        .chain(p.raw_high.as_mut())
        .chain(p.raw_low.as_mut())
        .for_each(map);
    }
}

/// The most tables of a search besides its own.
pub const MAX_TABLES: usize = 32;

const TABLE_FIELDS: [&str; 7] = [
    "name", "group_by", "agg", "having", "order_by", "limit", "offset",
];

/// A table as the query gives it.
struct TableText<'q> {
    name: String,
    group_by: &'q Value,
    agg: &'q Value,
    having: &'q Value,
    order_by: &'q Value,
    limit: &'q Value,
    offset: &'q Value,
}

/// What every table of a search reads: the expanded `let`s, the measures, the named
/// columns and whether `sample_matched` is given.
struct TableContext<'c> {
    expanded: &'c BTreeMap<String, String>,
    measures: &'c BTreeMap<String, Measure>,
    column_of: &'c Columns<'c>,
    names: &'c [String],
    sample: bool,
    /// The number of keys of `sample_matched.by`.
    strata: usize,
}

/// The most keys of `sample_matched.by`.
pub const MAX_STRATA: usize = 2;

/// A key as written, its DSL added to `roots`.
fn group_key(
    spec: KeySpec,
    place: &str,
    expanded: &BTreeMap<String, String>,
    roots: &mut Roots,
) -> Result<GroupKey, QqlError> {
    Ok(match spec {
        KeySpec::Year => GroupKey::Year,
        KeySpec::Month => GroupKey::Month,
        KeySpec::Date => GroupKey::Date,
        KeySpec::Code => GroupKey::Code,
        KeySpec::Weekday => GroupKey::Weekday,
        KeySpec::FillWeekday => GroupKey::FillWeekday,
        KeySpec::Segment(n) => GroupKey::Segment(n),
        KeySpec::Part(d) => GroupKey::Part(d),
        KeySpec::Stratum(k) => GroupKey::Stratum(k),
        KeySpec::Regime(cond) => GroupKey::Regime(roots.add(
            place,
            &substitute(&cond, expanded),
            true,
            Want::Condition,
        )?),
        KeySpec::Bucket(value, k, full) => GroupKey::Bucket(
            roots.add(place, &substitute(&value, expanded), true, Want::Value)?,
            k,
            full,
        ),
        KeySpec::Key(value) => {
            GroupKey::Key(roots.add(place, &substitute(&value, expanded), true, Want::Value)?)
        }
        KeySpec::Sector(input) => {
            GroupKey::Sector(roots.add(place, &substitute(&input, expanded), true, Want::Key)?)
        }
    })
}

/// A table checked (its keys' roots added to `roots`), and its canonical fields
/// (`group_by`, `agg`, `order_by`, `limit`; and `name` for one of `tables`).
fn table(
    text: &TableText<'_>,
    context: &TableContext<'_>,
    roots: &mut Roots,
) -> Result<(Table, Map<String, Value>), QqlError> {
    let at = |field: &str| {
        if text.name.is_empty() {
            field.to_owned()
        } else {
            format!("tables `{}`.{field}", text.name)
        }
    };
    let key_texts = list(text.group_by, &at("group_by"))?;
    if key_texts.len() > MAX_KEYS {
        return Err(invalid(
            "QQL_INVALID_GROUP_BY",
            format!("{} は{MAX_KEYS}個までです", at("group_by")),
        ));
    }
    for key in &key_texts {
        reject_lookahead(key, &format!("group_by `{key}`"), context.measures)?;
    }
    let mut keys = Vec::new();
    for key in &key_texts {
        let place = format!("group_by `{key}`");
        let spec = parse_key(key)?;
        if let KeySpec::Stratum(k) = spec
            && k >= context.strata
        {
            return Err(invalid(
                "QQL_INVALID_GROUP_BY",
                format!(
                    "{place}: sample_matched.by に{}個目のキーがありません（stratum は by の層）",
                    k + 1
                ),
            ));
        }
        keys.push(group_key(spec, &place, context.expanded, roots)?);
    }
    let unique: BTreeSet<&String> = key_texts.iter().collect();
    if unique.len() != key_texts.len() {
        return Err(invalid(
            "QQL_INVALID_GROUP_BY",
            format!("{} に同じ項目が2回あります", at("group_by")),
        ));
    }
    let agg_texts = strings(text.agg, &at("agg"))?;
    if !keys.is_empty() && agg_texts.is_empty() {
        return Err(invalid(
            "QQL_INVALID_QUERY",
            "group_by には agg が必要です（例: {\"n\": \"count()\"}）",
        ));
    }
    let mut aggs = Vec::new();
    let mut agg_names = Vec::new();
    for (name, agg) in &agg_texts {
        if !valid_name(name) || key_texts.iter().any(|k| k == name) {
            return Err(invalid(
                "QQL_INVALID_NAME",
                format!(
                    "集計の名前 `{name}` は英字か_で始まる英数字と_で、group_by の項目と別の名前です"
                ),
            ));
        }
        let parsed = parse_agg(agg, context.column_of).map_err(|error| {
            crate::expr::naming_columns(error, context.names.iter().map(String::as_str))
        })?;
        // The days `t_nonoverlap` takes must be spaced by the horizon of the measure it reads
        // or more: closer ones share the days of their holding, and the t comes out larger
        // than the independent days give.
        if let Some((daily, h)) = parsed.t_nonoverlap() {
            let mut columns = BTreeSet::new();
            daily.columns(&mut columns);
            for column in columns {
                let Some(measure) = context
                    .names
                    .get(column)
                    .and_then(|n| context.measures.get(n))
                else {
                    continue;
                };
                if h < measure.horizon() {
                    return Err(invalid(
                        "QQL_INVALID_QUERY",
                        format!(
                            "{} の `{agg}`: h={h} は、読む測る列 `{}` の{}日より短く、保有の日が重なってtが大きく出ます（h を {} 以上にしてください）",
                            at(&format!("agg `{name}`")),
                            context.names[column],
                            measure.horizon(),
                            measure.horizon()
                        ),
                    ));
                }
            }
        }
        aggs.push(parsed);
        agg_names.push(name.clone());
    }
    if aggs.iter().any(Agg::sampled) {
        if !context.sample {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                "matched・matched_sd・matched_quantile・pool・daily_excess には sample_matched が必要です",
            ));
        }
        // The rows drawn on a day go to the day's group: every key is the day's.
        for (key, text) in keys.iter().zip(&key_texts) {
            let daily = match key {
                GroupKey::Year
                | GroupKey::Month
                | GroupKey::Date
                | GroupKey::Weekday
                | GroupKey::FillWeekday
                | GroupKey::Segment(_)
                | GroupKey::Part(_)
                | GroupKey::Stratum(_) => true,
                GroupKey::Regime(k) => !roots.roots[*k].instrument,
                GroupKey::Code | GroupKey::Bucket(..) | GroupKey::Sector(_) | GroupKey::Key(_) => {
                    false
                }
            };
            if !daily {
                return Err(invalid(
                    "QQL_INVALID_GROUP_BY",
                    format!(
                        "matched・pool・daily_excess と使う group_by は日ごとに決まる項目だけです（year・month・date・市場の値の regime、sample_matched.by の stratum）。`{text}` は銘柄ごとに決まります"
                    ),
                ));
            }
        }
    }
    let mut table = Table {
        name: text.name.clone(),
        keys,
        key_names: key_texts.clone(),
        aggs,
        agg_names,
        having: None,
        order: Vec::new(),
        limit: DEFAULT_LIMIT,
        offset: 0,
    };
    let having = match text.having {
        Value::Null => None,
        Value::String(h) if !h.trim().is_empty() && table.grouped() => {
            let h = h.trim().to_owned();
            let names = &table.agg_names;
            let column = |name: &str| names.iter().position(|n| n == name).map(|c| (c, false));
            let what = format!(
                "{} `{h}`（読めるのは agg の列: {}）",
                at("having"),
                names.join(", ")
            );
            table.having = Some(parse_having(&h, &column, &what)?);
            Some(h)
        }
        Value::String(h) if h.trim().is_empty() => {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                format!(
                    "{} が空です。agg の列を読む条件（例: \"n >= 30\"）を書くか、項目ごと外してください",
                    at("having")
                ),
            ));
        }
        Value::String(_) if !table.grouped() => {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                format!("{} は集計（agg）のある表にだけ書けます", at("having")),
            ));
        }
        _ => {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                format!(
                    "{} は agg の列を読む条件の文字列です（例: \"n >= 30 & r > 0\"）",
                    at("having")
                ),
            ));
        }
    };
    let outputs = table.output_columns(context.names);
    let order_texts = list(text.order_by, &at("order_by"))?;
    for text in &order_texts {
        let (name, descending) = match text.rsplit_once(char::is_whitespace) {
            Some((name, dir)) if dir.eq_ignore_ascii_case("desc") => (name.trim(), true),
            Some((name, dir)) if dir.eq_ignore_ascii_case("asc") => (name.trim(), false),
            _ => (text.as_str(), false),
        };
        if !table.grouped() && context.measures.contains_key(name) {
            return Err(invalid(
                "QQL_LOOKAHEAD",
                format!("order_by `{name}`: measureの列では並べられません（aggでだけ読めます）"),
            ));
        }
        let column = outputs.iter().position(|c| c == name).ok_or_else(|| {
            invalid(
                "QQL_INVALID_QUERY",
                format!(
                    "order_by `{name}` は出力の列ではありません（{}）",
                    outputs.join(", ")
                ),
            )
        })?;
        table.order.push(Order { column, descending });
    }
    table.limit = match text.limit {
        Value::Null => DEFAULT_LIMIT,
        Value::Number(n) => match n.as_u64() {
            Some(n) if (1..=MAX_LIMIT as u64).contains(&n) => n as usize,
            _ => {
                return Err(invalid(
                    "QQL_LIMIT_EXCEEDED",
                    format!("limit は1以上{MAX_LIMIT}以下です"),
                ));
            }
        },
        _ => return Err(invalid("QQL_INVALID_QUERY", "limit は整数です")),
    };
    table.offset = match text.offset {
        Value::Null => 0,
        Value::Number(n) => match n.as_u64() {
            Some(n) if n <= MAX_OFFSET as u64 => n as usize,
            _ => {
                return Err(invalid(
                    "QQL_LIMIT_EXCEEDED",
                    format!("offset は0以上{MAX_OFFSET}以下です"),
                ));
            }
        },
        _ => return Err(invalid("QQL_INVALID_QUERY", "offset は整数です")),
    };
    // A detail table holds `offset + limit` rows (twice that while it orders them), each of
    // the named columns and its day and instrument as 8 bytes, and the row's own overhead.
    if !table.grouped() {
        let row = (context.names.len() + 2) * 8 + DETAIL_ROW_OVERHEAD;
        let bytes = (table.limit + table.offset) * row;
        if bytes > MAX_DETAIL_BYTES {
            let most = MAX_DETAIL_BYTES / row;
            return Err(invalid(
                "QQL_LIMIT_EXCEEDED",
                format!(
                    "明細で保持する行が多すぎます: offset + limit は、列が{}個のこの検索で{most}以下です（今は{}）。集計（agg）で行数を減らすか、offset を小さくします",
                    context.names.len(),
                    table.limit + table.offset
                ),
            ));
        }
    }
    let order: Vec<Value> = table
        .order
        .iter()
        .map(|o| {
            json!(format!(
                "{} {}",
                outputs[o.column],
                if o.descending { "desc" } else { "asc" }
            ))
        })
        .collect();
    let mut canonical = Map::new();
    if !table.name.is_empty() {
        canonical.insert("name".into(), json!(table.name));
    }
    canonical.insert("group_by".into(), json!(key_texts));
    canonical.insert("agg".into(), json!(agg_texts));
    // Written only when given, so that the ids of the queries without it stay.
    if let Some(having) = having {
        canonical.insert("having".into(), json!(having));
    }
    canonical.insert("order_by".into(), Value::Array(order));
    canonical.insert("limit".into(), json!(table.limit));
    // Written only when given, so that the ids of the queries without it stay.
    if table.offset > 0 {
        canonical.insert("offset".into(), json!(table.offset));
    }
    Ok((table, canonical))
}

/// The most entries of `codes` and of `dates`.
pub const MAX_LISTED: usize = 5000;

/// `codes`: the instruments' ids (`JP_7203`), sorted; a code may also be written as the
/// four characters (`7203`) or J-Quants' five (`72030`), its letters in either case.
fn codes(value: &Value) -> Result<Option<Vec<String>>, QqlError> {
    let items = match value {
        Value::Null => return Ok(None),
        Value::Array(items) if !items.is_empty() && items.len() <= MAX_LISTED => items,
        _ => {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                format!(
                    "codes は1〜{MAX_LISTED}個の銘柄コード（\"7203\" か \"JP_7203\"）の配列です"
                ),
            ));
        }
    };
    let mut out = Vec::with_capacity(items.len());
    for (k, item) in items.iter().enumerate() {
        // The letters of a code (`130A`) are upper case in the data.
        let code = item
            .as_str()
            .map(str::trim)
            .unwrap_or("")
            .to_ascii_uppercase();
        let code = code.as_str();
        let id = if code.starts_with("JP_") && code.len() > 3 {
            Some(code.to_owned())
        } else if code.len() == 4 && code.bytes().all(|b| b.is_ascii_alphanumeric()) {
            Some(format!("JP_{code}"))
        } else {
            qrp_data::instrument_id(code).ok()
        };
        let Some(id) = id else {
            return Err(invalid(
                "QQL_INVALID_QUERY",
                format!("codes[{k}] は銘柄コード（\"7203\"・\"72030\"・\"JP_7203\"）です"),
            ));
        };
        out.push(id);
    }
    out.sort_unstable();
    out.dedup();
    Ok(Some(out))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(64), |mut out, b| {
        write!(out, "{b:02x}").unwrap();
        out
    })
}
