//! `trade_stats` of an `instruments` query (docs/spec/qql.md §2.8): the trades grouped by
//! instrument, buy year or month, or a column of the trade rows, and summed up by counts,
//! means, quantiles, shares and the return per day held. The groups and figures are only
//! shown (no label, no threshold).

use std::cmp::Ordering;

use serde_json::{Map, Value, json};

use crate::QqlError;
use crate::portfolio::number;

/// The groups a table has at most, by default and at most.
pub const DEFAULT_GROUPS: usize = 200;
pub const MAX_GROUPS: usize = 10_000;
/// The keys and the figures of one table.
const MAX_KEYS: usize = 3;
const MAX_AGGS: usize = 32;
const MAX_EDGES: usize = 32;

/// How the trades are grouped.
#[derive(Clone, Debug, PartialEq)]
enum Key {
    Instrument,
    BuyYear,
    BuyMonth,
    /// The values of the column at this index.
    Column(usize),
    /// The values of a figure of the trade (a column or a built-in), cut at the edges
    /// (`[e1, e2)`).
    Bins(Of, Vec<f64>),
}

/// What a figure is taken of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Of {
    /// The trade's multiple minus 1.
    Return,
    /// The sessions held.
    Sessions,
    /// The lowest low and the highest high since the fill over the fill's price, minus 1
    /// (`trade_list` rows' `max_drawdown` and `max_runup`; `grade.exit.all_trades`).
    Drawdown,
    Runup,
    /// The lowest close since the fill over the fill's price, minus 1.
    CloseDrawdown,
    /// The column at this index (a condition counts 1 or 0).
    Column(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Compare {
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Equal,
}

/// A figure of a group.
#[derive(Clone, Debug, PartialEq)]
enum Stat {
    Count,
    Open,
    PerDay,
    Mean(Of),
    Median(Of),
    Sum(Of),
    Min(Of),
    Max(Of),
    Std(Of),
    Quantile(Of, f64),
    /// The share of the known values that satisfy the comparison (`None`: the value is a
    /// condition and the share is of the true ones).
    Share(Of, Option<(Compare, f64)>),
    /// The number of different values among the trades (independent samples: the buy months,
    /// the instruments, the values of a column).
    Distinct(Distinct),
}

/// What `distinct(...)` counts the values of.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Distinct {
    Instrument,
    BuyYear,
    BuyMonth,
    BuyDate,
    /// The column at this index (unknown values are not counted).
    Column(usize),
}

/// How `across` sums up a figure over the groups of the table.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Across {
    /// The groups whose figure is above 0, below 0.
    Positive,
    Negative,
    Min,
    Max,
    /// The groups that have a value.
    Known,
}

/// A checked `trade_stats`.
#[derive(Clone, Debug)]
pub struct TradeStats {
    keys: Vec<(String, Key)>,
    stats: Vec<(String, Stat)>,
    /// The figure (by name; `trades` is the count) the groups are ordered by, and whether
    /// descending. `None`: by the keys.
    order: Option<(String, bool)>,
    limit: usize,
    /// `across`: per name, how, of which figure.
    across: Vec<(String, Across, String)>,
    canonical: Value,
}

impl TradeStats {
    /// The names of the columns of the trade rows it reads (the keys' and the figures').
    pub fn canonical(&self) -> &Value {
        &self.canonical
    }
}

impl TradeStats {
    /// Shows the keys named `from` as `to` (the canonical form too): the hidden columns a
    /// `regime(...)` key was written as.
    pub fn relabel(&mut self, renames: &[(String, String)]) {
        for (label, _) in &mut self.keys {
            if let Some((_, to)) = renames.iter().find(|(from, _)| from == label) {
                *label = to.clone();
            }
        }
        if let Some(Value::Array(written)) = self.canonical.get_mut("group_by") {
            for item in written {
                let hit = item
                    .as_str()
                    .and_then(|name| renames.iter().find(|(from, _)| from == name));
                if let Some((_, to)) = hit {
                    *item = json!(to);
                }
            }
        }
    }

    /// The label of the first group key that cuts a figure of the trade's outcome (`return`,
    /// `sessions`, `max_drawdown`, ...) into bins, if there is one: such a key means another
    /// thing for the candidates' trades (`expected`), so they cannot be set beside the strategy's
    /// group by group.
    pub fn outcome_key(&self) -> Option<&str> {
        self.keys.iter().find_map(|(label, key)| match key {
            Key::Bins(of, _) if !matches!(of, Of::Column(_)) => Some(label.as_str()),
            _ => None,
        })
    }
}

/// A group key's value as it orders the groups (`None`: unknown or a text), and as it is shown.
type KeyValue = (Option<f64>, Value);

/// A trade as the table reads it.
pub struct StatRow<'a> {
    pub instrument: &'a str,
    pub buy_date: &'a str,
    /// The multiple minus 1.
    pub ret: f64,
    pub sessions: f64,
    pub open: bool,
    pub drawdown: f64,
    pub runup: f64,
    pub close_drawdown: f64,
    /// The columns' values as numbers (NaN: unknown).
    pub cells: Vec<f64>,
}

fn invalid(message: impl Into<String>) -> QqlError {
    QqlError::new("QQL_INVALID_QUERY", message.into())
}

/// Checks `trade_stats` (without its `columns`, which the caller took): `{group_by?, agg,
/// order_by?, limit?}`. `names` are the columns of the trade rows.
pub fn parse(value: &Value, names: &[String]) -> Result<TradeStats, QqlError> {
    let bad = |what: &str| invalid(format!("trade_stats の{what}"));
    let Value::Object(map) = value else {
        return Err(bad(
            " 形は {\"columns\"?, \"group_by\"?, \"agg\", \"order_by\"?, \"limit\"?} のobjectです",
        ));
    };
    if let Some(unknown) = map.keys().find(|k| {
        !["columns", "group_by", "agg", "across", "order_by", "limit"].contains(&k.as_str())
    }) {
        return Err(bad(&format!(
            " `{unknown}` は知らない項目です（columns, group_by, agg, across, order_by, limit）"
        )));
    }
    let column = |name: &str| names.iter().position(|n| n == name);
    let mut keys: Vec<(String, Key)> = Vec::new();
    let mut written: Vec<Value> = Vec::new();
    match map.get("group_by") {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            if items.len() > MAX_KEYS {
                return Err(bad(&format!(" group_by は{MAX_KEYS}個までです")));
            }
            for item in items {
                let (label, key) = match item {
                    Value::String(text) => match text.as_str() {
                        "instrument_id" => (text.clone(), Key::Instrument),
                        "buy_year" => (text.clone(), Key::BuyYear),
                        "buy_month" => (text.clone(), Key::BuyMonth),
                        name => match column(name) {
                            Some(at) => (text.clone(), Key::Column(at)),
                            None => {
                                return Err(bad(&format!(
                                    " group_by の `{name}` は知らない名前です（instrument_id, buy_year, buy_month, または trade_list / trade_stats の columns の名前）"
                                )));
                            }
                        },
                    },
                    Value::Object(parts) => {
                        let (Some(Value::String(name)), Some(Value::Array(edges))) =
                            (parts.get("column"), parts.get("edges"))
                        else {
                            return Err(bad(
                                " group_by の区切りは {\"column\": 名前, \"edges\": [数, ...]} です",
                            ));
                        };
                        if parts.len() != 2 {
                            return Err(bad(" group_by の区切りは column と edges だけです"));
                        }
                        let Some(at) = of_name(name, names) else {
                            return Err(bad(&format!(
                                " group_by の column `{name}` は columns の名前でも {BUILT_IN} でもありません"
                            )));
                        };
                        let edges: Vec<f64> = edges.iter().filter_map(Value::as_f64).collect();
                        if edges.len() != parts["edges"].as_array().map_or(0, Vec::len)
                            || edges.is_empty()
                            || edges.len() > MAX_EDGES
                            || edges.windows(2).any(|w| w[0] >= w[1])
                        {
                            return Err(bad(&format!(" edges は昇順の数で1〜{MAX_EDGES}個です")));
                        }
                        (name.clone(), Key::Bins(at, edges))
                    }
                    _ => {
                        return Err(bad(
                            " group_by の要素は名前の文字列か {\"column\", \"edges\"} です",
                        ));
                    }
                };
                if keys.iter().any(|(l, _)| *l == label) {
                    return Err(bad(&format!(" group_by に `{label}` が2回あります")));
                }
                written.push(match &key {
                    Key::Bins(_, edges) => json!({"column": label, "edges": edges}),
                    _ => json!(label),
                });
                keys.push((label, key));
            }
        }
        Some(_) => return Err(bad(" group_by は配列です")),
    }
    let mut stats: Vec<(String, Stat)> = Vec::new();
    let mut canonical_stats = Map::new();
    match map.get("agg") {
        Some(Value::Object(aggs)) if !aggs.is_empty() => {
            if aggs.len() > MAX_AGGS {
                return Err(bad(&format!(" agg は{MAX_AGGS}個までです")));
            }
            for (name, spec) in aggs {
                if name == "trades" || keys.iter().any(|(l, _)| l == name) {
                    return Err(bad(&format!(
                        " agg の名前 `{name}` は group_by の名前・`trades` と重なります"
                    )));
                }
                let Value::String(text) = spec else {
                    return Err(bad(&format!(" agg の `{name}` は式の文字列です")));
                };
                let stat = parse_stat(text, names)
                    .map_err(|why| bad(&format!(" agg の `{name}` = `{text}`: {why}")))?;
                canonical_stats.insert(
                    name.clone(),
                    json!(text.split_whitespace().collect::<String>()),
                );
                stats.push((name.clone(), stat));
            }
        }
        _ => return Err(bad(" agg は {名前: 集計の式} のobjectです（1個以上）")),
    }
    stats.sort_by(|a, b| a.0.cmp(&b.0));
    let mut across: Vec<(String, Across, String)> = Vec::new();
    match map.get("across") {
        None | Some(Value::Null) => {}
        Some(Value::Object(items)) if !items.is_empty() && items.len() <= MAX_AGGS => {
            for (name, spec) in items {
                let Value::String(text) = spec else {
                    return Err(bad(&format!(" across の `{name}` は式の文字列です")));
                };
                if name == "trades" || keys.iter().any(|(l, _)| l == name) {
                    return Err(bad(&format!(
                        " across の名前 `{name}` は group_by の名前・`trades` と重なります"
                    )));
                }
                let (how, figure) = parse_across(text, &stats)
                    .map_err(|why| bad(&format!(" across の `{name}` = `{text}`: {why}")))?;
                across.push((name.clone(), how, figure));
            }
            across.sort_by(|a, b| a.0.cmp(&b.0));
        }
        Some(_) => {
            return Err(bad(&format!(
                " across は {{名前: 要約の式}} のobjectです（1〜{MAX_AGGS}個）"
            )));
        }
    }
    let limit = match map.get("limit") {
        None | Some(Value::Null) => DEFAULT_GROUPS,
        Some(v) => match v.as_u64() {
            Some(n) if (1..=MAX_GROUPS as u64).contains(&n) => n as usize,
            _ => return Err(bad(&format!(" limit は1〜{MAX_GROUPS}の整数です"))),
        },
    };
    let order = match map.get("order_by") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let mut parts = text.split_whitespace();
            let name = parts.next().unwrap_or_default();
            let descending = match parts.next() {
                None | Some("asc") => false,
                Some("desc") => true,
                _ => return Err(bad(" order_by の向きは desc か asc です")),
            };
            if parts.next().is_some() || !(name == "trades" || stats.iter().any(|(n, _)| n == name))
            {
                return Err(bad(
                    " order_by は「agg の名前（または trades）[desc]」の形です",
                ));
            }
            Some((name.to_owned(), descending))
        }
        Some(_) => return Err(bad(" order_by は文字列です")),
    };
    let mut canonical = json!({
        "group_by": written,
        "agg": Value::Object(canonical_stats),
        "limit": limit,
    });
    if !across.is_empty() {
        canonical["across"] = Value::Object(
            map["across"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, text)| {
                    let text = text.as_str().unwrap_or_default();
                    (
                        name.clone(),
                        json!(text.split_whitespace().collect::<String>()),
                    )
                })
                .collect(),
        );
    }
    if let Some((name, descending)) = &order {
        canonical["order_by"] = json!(format!("{name}{}", if *descending { " desc" } else { "" }));
    }
    Ok(TradeStats {
        keys,
        stats,
        order,
        limit,
        across,
        canonical,
    })
}

/// The built-in figures of a trade a table can read besides the columns.
const BUILT_IN: &str = "return・sessions・max_drawdown・max_runup・max_close_drawdown";

/// What `name` is read of: `return` and `sessions` first (as before); then a column of the
/// same name (so that a query that already names a column `max_drawdown` reads its own
/// column, as it did); then the built-in `max_drawdown`, `max_runup`, `max_close_drawdown`.
fn of_name(name: &str, names: &[String]) -> Option<Of> {
    match name {
        "return" => return Some(Of::Return),
        "sessions" => return Some(Of::Sessions),
        _ => {}
    }
    if let Some(at) = names.iter().position(|n| n == name) {
        return Some(Of::Column(at));
    }
    match name {
        "max_drawdown" => Some(Of::Drawdown),
        "max_runup" => Some(Of::Runup),
        "max_close_drawdown" => Some(Of::CloseDrawdown),
        _ => None,
    }
}

/// `count`, `open`, `per_day`, `mean(x)`, `median(x)`, `sum(x)`, `min(x)`, `max(x)`,
/// `std(x)`, `quantile(x, p)`, `share(x <op> number)`, `share(condition column)`,
/// `distinct(instrument_id | buy_year | buy_month | buy_date | column)`.
fn parse_stat(text: &str, names: &[String]) -> Result<Stat, String> {
    let text = text.trim();
    match text {
        "count" => return Ok(Stat::Count),
        "open" => return Ok(Stat::Open),
        "per_day" => return Ok(Stat::PerDay),
        _ => {}
    }
    let (function, rest) = text
        .split_once('(')
        .ok_or_else(|| "count, open, per_day か 関数(...) の形です".to_owned())?;
    let inner = rest
        .strip_suffix(')')
        .ok_or_else(|| "閉じ括弧がありません".to_owned())?
        .trim();
    let of = |name: &str| -> Result<Of, String> {
        of_name(name.trim(), names).ok_or_else(|| {
            format!(
                "`{}` は {BUILT_IN}・columns の名前のどれでもありません",
                name.trim()
            )
        })
    };
    match function.trim() {
        "mean" => Ok(Stat::Mean(of(inner)?)),
        "median" => Ok(Stat::Median(of(inner)?)),
        "sum" => Ok(Stat::Sum(of(inner)?)),
        "min" => Ok(Stat::Min(of(inner)?)),
        "max" => Ok(Stat::Max(of(inner)?)),
        "std" => Ok(Stat::Std(of(inner)?)),
        "quantile" => {
            let (name, p) = inner
                .rsplit_once(',')
                .ok_or_else(|| "quantile(x, p) の形です".to_owned())?;
            let p: f64 = p
                .trim()
                .parse()
                .map_err(|_| "p は0〜1の数です".to_owned())?;
            if !(0.0..=1.0).contains(&p) {
                return Err("p は0〜1の数です".into());
            }
            Ok(Stat::Quantile(of(name)?, p))
        }
        "distinct" => {
            let which = match inner.trim() {
                "instrument_id" => Distinct::Instrument,
                "buy_year" => Distinct::BuyYear,
                "buy_month" => Distinct::BuyMonth,
                "buy_date" => Distinct::BuyDate,
                name => match names.iter().position(|n| n == name) {
                    Some(at) => Distinct::Column(at),
                    None => {
                        return Err(format!(
                            "`{name}` は instrument_id・buy_year・buy_month・buy_date・columns の名前のどれでもありません"
                        ));
                    }
                },
            };
            Ok(Stat::Distinct(which))
        }
        "share" => {
            for (symbol, compare) in [
                ("<=", Compare::LessEqual),
                (">=", Compare::GreaterEqual),
                ("==", Compare::Equal),
                ("<", Compare::Less),
                (">", Compare::Greater),
            ] {
                if let Some((name, value)) = inner.split_once(symbol) {
                    let value: f64 = value
                        .trim()
                        .parse()
                        .map_err(|_| "比べる値は数です".to_owned())?;
                    return Ok(Stat::Share(of(name)?, Some((compare, value))));
                }
            }
            Ok(Stat::Share(of(inner)?, None))
        }
        other => Err(format!(
            "`{other}` は知らない集計です（count, open, per_day, mean, median, sum, min, max, std, quantile, share, distinct）"
        )),
    }
}

/// `positive(name)`, `negative(name)`, `min(name)`, `max(name)`, `known(name)` over the groups
/// of the table, `name` being one of its figures.
fn parse_across(text: &str, stats: &[(String, Stat)]) -> Result<(Across, String), String> {
    let (function, rest) = text
        .trim()
        .split_once('(')
        .ok_or_else(|| "positive(名前) の形です".to_owned())?;
    let name = rest
        .strip_suffix(')')
        .ok_or_else(|| "閉じ括弧がありません".to_owned())?
        .trim();
    let how = match function.trim() {
        "positive" => Across::Positive,
        "negative" => Across::Negative,
        "min" => Across::Min,
        "max" => Across::Max,
        "known" => Across::Known,
        other => {
            return Err(format!(
                "`{other}` は知らない要約です（positive, negative, min, max, known）"
            ));
        }
    };
    if !stats.iter().any(|(n, _)| n == name) {
        return Err(format!("`{name}` は agg の名前ではありません"));
    }
    Ok((how, name.to_owned()))
}

/// What `across` says of `values`, the figure of each group (`None`: unknown):
/// `{value, groups}`, `groups` being the number of groups that have a value.
fn across_of(how: Across, values: &[Option<f64>]) -> Value {
    let known: Vec<f64> = values.iter().flatten().copied().collect();
    let value = match how {
        Across::Positive => json!(known.iter().filter(|v| **v > 0.0).count()),
        Across::Negative => json!(known.iter().filter(|v| **v < 0.0).count()),
        Across::Known => json!(known.len()),
        Across::Min => known
            .iter()
            .copied()
            .reduce(f64::min)
            .map_or(Value::Null, number),
        Across::Max => known
            .iter()
            .copied()
            .reduce(f64::max)
            .map_or(Value::Null, number),
    };
    json!({
        "value": value,
        "groups": known.len(),
        "unknown": values.len() - known.len(),
    })
}

/// The value a figure is taken of in a trade (NaN: unknown).
fn value_of(row: &StatRow, of: Of) -> f64 {
    match of {
        Of::Return => row.ret,
        Of::Sessions => row.sessions,
        Of::Drawdown => row.drawdown,
        Of::Runup => row.runup,
        Of::CloseDrawdown => row.close_drawdown,
        Of::Column(at) => row.cells[at],
    }
}

fn quantile(sorted: &[f64], p: f64) -> f64 {
    let position = p * (sorted.len() - 1) as f64;
    let (below, above) = (position.floor() as usize, position.ceil() as usize);
    sorted[below] + (sorted[above] - sorted[below]) * (position - below as f64)
}

fn figure(stat: &Stat, rows: &[&StatRow]) -> Value {
    let known = |of: Of| -> Vec<f64> {
        rows.iter()
            .map(|row| value_of(row, of))
            .filter(|v| v.is_finite())
            .collect()
    };
    let sorted = |of: Of| {
        let mut values = known(of);
        values.sort_by(f64::total_cmp);
        values
    };
    let some = |values: &[f64], f: &dyn Fn(&[f64]) -> f64| {
        if values.is_empty() {
            Value::Null
        } else {
            number(f(values))
        }
    };
    match stat {
        Stat::Count => json!(rows.len()),
        Stat::Open => json!(rows.iter().filter(|r| r.open).count()),
        Stat::PerDay => {
            let days: f64 = rows.iter().map(|r| r.sessions).sum();
            if days > 0.0 {
                number(rows.iter().map(|r| r.ret).sum::<f64>() / days)
            } else {
                Value::Null
            }
        }
        Stat::Mean(of) => some(&known(*of), &|v| v.iter().sum::<f64>() / v.len() as f64),
        Stat::Median(of) => some(&sorted(*of), &|v| quantile(v, 0.5)),
        Stat::Sum(of) => {
            let values = known(*of);
            if values.is_empty() {
                Value::Null
            } else {
                number(values.iter().sum())
            }
        }
        Stat::Min(of) => some(&sorted(*of), &|v| v[0]),
        Stat::Max(of) => some(&sorted(*of), &|v| v[v.len() - 1]),
        Stat::Std(of) => some(&known(*of), &|v| {
            let mean = v.iter().sum::<f64>() / v.len() as f64;
            (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
        }),
        Stat::Quantile(of, p) => some(&sorted(*of), &|v| quantile(v, *p)),
        Stat::Distinct(which) => {
            let mut seen = std::collections::HashSet::new();
            for row in rows {
                match which {
                    Distinct::Instrument => seen.insert(row.instrument.to_owned()),
                    Distinct::BuyYear => seen.insert(row.buy_date.chars().take(4).collect()),
                    Distinct::BuyMonth => seen.insert(row.buy_date.chars().take(7).collect()),
                    Distinct::BuyDate => seen.insert(row.buy_date.to_owned()),
                    Distinct::Column(at) => {
                        let v = row.cells[*at];
                        v.is_finite() && seen.insert(v.to_bits().to_string())
                    }
                };
            }
            json!(seen.len())
        }
        Stat::Share(of, condition) => {
            let values = known(*of);
            if values.is_empty() {
                return Value::Null;
            }
            let held = values
                .iter()
                .filter(|&&v| match condition {
                    None => v != 0.0,
                    Some((Compare::Less, x)) => v < *x,
                    Some((Compare::LessEqual, x)) => v <= *x,
                    Some((Compare::Greater, x)) => v > *x,
                    Some((Compare::GreaterEqual, x)) => v >= *x,
                    Some((Compare::Equal, x)) => v == *x,
                })
                .count();
            number(held as f64 / values.len() as f64)
        }
    }
}

/// A group key of a trade, as the value that orders the groups and the JSON it is shown as.
fn key_of(key: &Key, row: &StatRow, conditions: &[bool]) -> KeyValue {
    let text = |t: String| (None, json!(t));
    let cell = |at: usize| -> KeyValue {
        let v = row.cells[at];
        if !v.is_finite() {
            (None, Value::Null)
        } else if conditions[at] {
            (Some(v), json!(v != 0.0))
        } else {
            (Some(v), number(v))
        }
    };
    match key {
        Key::Instrument => text(row.instrument.to_owned()),
        Key::BuyYear => text(row.buy_date.chars().take(4).collect()),
        Key::BuyMonth => text(row.buy_date.chars().take(7).collect()),
        Key::Column(at) => cell(*at),
        Key::Bins(of, edges) => {
            let v = value_of(row, *of);
            if !v.is_finite() {
                return (None, Value::Null);
            }
            let bin = edges.partition_point(|e| *e <= v);
            let label = match bin {
                0 => format!("<{}", edges[0]),
                n if n == edges.len() => format!(">={}", edges[n - 1]),
                n => format!("[{},{})", edges[n - 1], edges[n]),
            };
            (Some(bin as f64), json!(label))
        }
    }
}

/// Orders group keys: unknown (null) last, numbers by value, then texts.
fn order_values(a: &KeyValue, b: &KeyValue) -> Ordering {
    match (&a.1, &b.1) {
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => Ordering::Greater,
        (_, Value::Null) => Ordering::Less,
        _ => match (a.0, b.0) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            _ => a.1.to_string().cmp(&b.1.to_string()),
        },
    }
}

/// `across` over the shown groups' `difference`s (all of the groups unless `limit` cut some).
fn across_over(spec: &TradeStats, shown: &[Value]) -> Map<String, Value> {
    spec.across
        .iter()
        .map(|(name, how, figure)| {
            let values: Vec<Option<f64>> = shown
                .iter()
                .map(|row| row["figures"][figure.as_str()]["difference"].as_f64())
                .collect();
            (name.clone(), across_of(*how, &values))
        })
        .collect()
}

/// The quantile `p` of `(value, weight)` pairs sorted by value, every weight above 0: each
/// value sits at the middle of its weight along the line of the total weight, the line is
/// stretched so that the first sits at 0 and the last at 1, and the quantile is read off the
/// line between the two values around `p`. With every weight 1 that is the position
/// `p * (n - 1)` of [`quantile`], and a value with a large weight holds the quantiles around it.
fn weighted_quantile(sorted: &[(f64, f64)], p: f64) -> f64 {
    if sorted.len() == 1 {
        return sorted[0].0;
    }
    let middle = |before: f64, weight: f64| before + weight / 2.0;
    let first = middle(0.0, sorted[0].1);
    let total: f64 = sorted.iter().map(|x| x.1).sum();
    let span = middle(
        total - sorted[sorted.len() - 1].1,
        sorted[sorted.len() - 1].1,
    ) - first;
    let mut before = 0.0;
    let mut previous = (0.0, sorted[0].0);
    for &(value, weight) in sorted {
        let at = (middle(before, weight) - first) / span;
        if at >= p {
            let (from, low) = previous;
            return if at > from {
                low + (value - low) * (p - from) / (at - from)
            } else {
                value
            };
        }
        previous = (at, value);
        before += weight;
    }
    sorted[sorted.len() - 1].0
}

/// Values and their weights.
type Weighted = [(f64, f64)];

/// The expectation's trades of one group, kept as the numbers the figures read and nothing
/// else, oldest first, each with its weight (above 0).
pub struct WeightedRows {
    weights: Vec<f64>,
    open: Vec<bool>,
    /// The figures of the trades (`ofs.len()` each, in order).
    pool: Vec<f64>,
    ofs: Vec<Of>,
}

impl WeightedRows {
    fn len(&self) -> usize {
        self.weights.len()
    }

    fn value(&self, i: usize, of: Of) -> f64 {
        let at = self.ofs.iter().position(|o| *o == of).expect("collected");
        self.pool[i * self.ofs.len() + at]
    }

    /// The trades' `(return, sessions, weight)`, in the order of the trades.
    pub fn returns(&self) -> impl Iterator<Item = (f64, f64, f64)> + '_ {
        (0..self.len()).map(|i| {
            (
                self.value(i, Of::Return),
                self.value(i, Of::Sessions),
                self.weights[i],
            )
        })
    }
}

/// A figure of the trades with weights (`rows`: the trades of a group and their weights, each
/// above 0): what the figure is on average of a trade drawn with those weights, not of one
/// sample. A count is the sum of the weights, a mean, share and quantile are weighted, a sum is
/// the sum of the weighted values, `min` and `max` are those of the trades that have a weight,
/// and `distinct` is not a figure of a distribution (null).
fn weighted_figure(stat: &Stat, rows: &WeightedRows) -> Value {
    let pairs = |of: Of| -> Vec<(f64, f64)> {
        (0..rows.len())
            .map(|i| (rows.value(i, of), rows.weights[i]))
            .filter(|(v, _)| v.is_finite())
            .collect()
    };
    let sorted = |of: Of| {
        let mut values = pairs(of);
        values.sort_by(|a, b| a.0.total_cmp(&b.0));
        values
    };
    let total = |values: &Weighted| -> f64 { values.iter().map(|x| x.1).sum() };
    let some = |values: &Weighted, f: &dyn Fn(&Weighted) -> f64| {
        if values.is_empty() {
            Value::Null
        } else {
            number(f(values))
        }
    };
    match stat {
        Stat::Count => number(rows.weights.iter().sum()),
        Stat::Open => number(
            rows.weights
                .iter()
                .zip(&rows.open)
                .filter(|(_, open)| **open)
                .map(|(w, _)| w)
                .sum(),
        ),
        Stat::PerDay => {
            let days: f64 = (0..rows.len())
                .map(|i| rows.value(i, Of::Sessions) * rows.weights[i])
                .sum();
            if days > 0.0 {
                number(
                    (0..rows.len())
                        .map(|i| rows.value(i, Of::Return) * rows.weights[i])
                        .sum::<f64>()
                        / days,
                )
            } else {
                Value::Null
            }
        }
        Stat::Mean(of) => some(&pairs(*of), &|v| {
            v.iter().map(|(x, w)| x * w).sum::<f64>() / total(v)
        }),
        Stat::Median(of) => some(&sorted(*of), &|v| weighted_quantile(v, 0.5)),
        Stat::Quantile(of, p) => some(&sorted(*of), &|v| weighted_quantile(v, *p)),
        Stat::Sum(of) => some(&pairs(*of), &|v| v.iter().map(|(x, w)| x * w).sum()),
        Stat::Min(of) => some(&sorted(*of), &|v| v[0].0),
        Stat::Max(of) => some(&sorted(*of), &|v| v[v.len() - 1].0),
        Stat::Std(of) => some(&pairs(*of), &|v| {
            let mean = v.iter().map(|(x, w)| x * w).sum::<f64>() / total(v);
            (v.iter().map(|(x, w)| w * (x - mean).powi(2)).sum::<f64>() / total(v)).sqrt()
        }),
        Stat::Distinct(_) => Value::Null,
        Stat::Share(of, condition) => {
            let values = pairs(*of);
            if values.is_empty() {
                return Value::Null;
            }
            let held: f64 = values
                .iter()
                .filter(|(v, _)| match condition {
                    None => *v != 0.0,
                    Some((Compare::Less, x)) => v < x,
                    Some((Compare::LessEqual, x)) => v <= x,
                    Some((Compare::Greater, x)) => v > x,
                    Some((Compare::GreaterEqual, x)) => v >= x,
                    Some((Compare::Equal, x)) => v == x,
                })
                .map(|(_, w)| w)
                .sum();
            number(held / total(&values))
        }
    }
}

/// One group's trades as they are found (the numbers the figures read, the order they were
/// bought in and the decision day that gives the weight).
#[derive(Default)]
struct Collected {
    at: Vec<(u32, i32)>,
    open: Vec<bool>,
    pool: Vec<f64>,
}

/// The trades of the expectation, taken in as they end (no trade is kept whole: a run over a
/// large population has millions), grouped as `trade_stats` groups the strategy's, and the
/// weighted rows of every group once the weights are known ([`ExpectedTrades::finish`]).
pub struct ExpectedTrades {
    /// Whether the trades are also kept by group (a `trade_stats` asked for them).
    grouped: bool,
    keys: Vec<Key>,
    conditions: Vec<bool>,
    /// The figures the groups' figures read, kept per trade.
    ofs: Vec<Of>,
    groups: std::collections::HashMap<String, Collected>,
    /// Every trade, for the summary: its return and sessions.
    all: Collected,
}

const ALL_OFS: [Of; 2] = [Of::Return, Of::Sessions];

impl ExpectedTrades {
    /// For `spec` (none: only the summary over all the trades is kept); `conditions[i]` tells
    /// whether column `i` is a condition.
    pub fn new(spec: Option<&TradeStats>, conditions: &[bool]) -> ExpectedTrades {
        let mut ofs: Vec<Of> = Vec::new();
        if let Some(spec) = spec {
            for (_, stat) in &spec.stats {
                let wanted: &[Of] = match stat {
                    Stat::PerDay => &[Of::Return, Of::Sessions],
                    Stat::Mean(of)
                    | Stat::Median(of)
                    | Stat::Sum(of)
                    | Stat::Min(of)
                    | Stat::Max(of)
                    | Stat::Std(of)
                    | Stat::Quantile(of, _)
                    | Stat::Share(of, _) => std::slice::from_ref(of),
                    Stat::Count | Stat::Open | Stat::Distinct(_) => &[],
                };
                for of in wanted {
                    if !ofs.contains(of) {
                        ofs.push(*of);
                    }
                }
            }
        }
        ExpectedTrades {
            grouped: spec.is_some(),
            keys: spec.map_or_else(Vec::new, |spec| {
                spec.keys.iter().map(|(_, key)| key.clone()).collect()
            }),
            conditions: conditions.to_vec(),
            ofs,
            groups: std::collections::HashMap::new(),
            all: Collected::default(),
        }
    }

    /// Takes in a trade: `seq` its place in the order the trades were bought in, `decided_on`
    /// the decision day that gives its weight.
    pub fn add(&mut self, seq: u32, decided_on: i32, row: &StatRow) {
        let note = |into: &mut Collected, ofs: &[Of]| {
            into.at.push((seq, decided_on));
            into.open.push(row.open);
            into.pool.extend(ofs.iter().map(|of| value_of(row, *of)));
        };
        note(&mut self.all, &ALL_OFS);
        if !self.grouped {
            return;
        }
        let id = Value::Array(
            self.keys
                .iter()
                .map(|key| key_of(key, row, &self.conditions).1)
                .collect(),
        )
        .to_string();
        let ofs = std::mem::take(&mut self.ofs);
        note(self.groups.entry(id).or_default(), &ofs);
        self.ofs = ofs;
    }

    /// Takes in the trades of another collection of the same `spec`, whose places in the
    /// order bought are none of this one's.
    pub fn append(&mut self, other: ExpectedTrades) {
        let join = |into: &mut Collected, from: Collected| {
            into.at.extend(from.at);
            into.open.extend(from.open);
            into.pool.extend(from.pool);
        };
        join(&mut self.all, other.all);
        for (id, collected) in other.groups {
            join(self.groups.entry(id).or_default(), collected);
        }
    }

    /// Gives every trade's decision day, return and sessions, in the order one run over all
    /// the instruments takes the trades in: by the day it ended (`ended`, one per trade as
    /// taken in), then its place in the order bought. Sums added in this order come out the
    /// same however the instruments are split between runs.
    pub fn each_as_ended(&self, ended: &[i32], mut give: impl FnMut(i32, f64, f64)) {
        let mut order: Vec<u32> = (0..self.all.at.len() as u32).collect();
        order.sort_unstable_by_key(|&i| (ended[i as usize], self.all.at[i as usize].0));
        for i in order {
            let i = i as usize;
            let trade = &self.all.pool[i * ALL_OFS.len()..(i + 1) * ALL_OFS.len()];
            give(self.all.at[i].1, trade[0], trade[1]);
        }
    }

    /// The weighted rows of every group, in the order the trades were bought in: a trade
    /// with a weight of 0 or less is left out. `weight(d)` is the weight of the trades decided
    /// on day `d`.
    pub fn finish(self, weight: &dyn Fn(i32) -> f64) -> ExpectedRows {
        let ready = |collected: Collected, ofs: &[Of]| -> WeightedRows {
            let mut order: Vec<usize> = (0..collected.at.len()).collect();
            order.sort_by_key(|&i| collected.at[i].0);
            let mut rows = WeightedRows {
                weights: Vec::new(),
                open: Vec::new(),
                pool: Vec::new(),
                ofs: ofs.to_vec(),
            };
            for i in order {
                let w = weight(collected.at[i].1);
                if w > 0.0 {
                    rows.weights.push(w);
                    rows.open.push(collected.open[i]);
                    rows.pool
                        .extend_from_slice(&collected.pool[i * ofs.len()..(i + 1) * ofs.len()]);
                }
            }
            rows
        };
        let ofs = self.ofs;
        ExpectedRows {
            groups: self
                .groups
                .into_iter()
                .map(|(id, collected)| (id, ready(collected, &ofs)))
                .filter(|(_, rows)| rows.len() > 0)
                .collect(),
            all: ready(self.all, &ALL_OFS),
        }
    }
}

/// The expectation's trades with their weights, by group and all together.
pub struct ExpectedRows {
    groups: std::collections::HashMap<String, WeightedRows>,
    all: WeightedRows,
}

impl ExpectedRows {
    /// Every trade with a weight, for the summary.
    pub fn all(&self) -> &WeightedRows {
        &self.all
    }
}

/// The shown groups of `table` (the result of [`run`]) set beside the same groups of the
/// expectation: `rows` are every trade a buy of any candidate would have made on the days the
/// strategy bought, each with the weight `weights[i]` (the strategy's buys that day over that
/// day's candidates), so that a figure is the mean over all the ways to pick the same number
/// from the same candidates. There is no draw and no seed: the same query gives the same
/// numbers. Per group: the strategy's `trades`, `expected_trades` (the sum of the weights) and
/// per figure `{strategy, expected, difference}` (the strategy's minus the expected; null when
/// either is unknown). A group the expectation has no trade in has no expected value. Only
/// figures, no label.
pub fn against_expected(spec: &TradeStats, table: &Value, expected: &ExpectedRows) -> Value {
    let members = &expected.groups;
    let labels: Vec<&str> = spec.keys.iter().map(|(l, _)| l.as_str()).collect();
    let mut shown = Vec::new();
    for row in table["rows"].as_array().into_iter().flatten() {
        let keys: Vec<Value> = labels.iter().map(|l| row[*l].clone()).collect();
        let found = members.get(&Value::Array(keys).to_string());
        let mut out = Map::new();
        for label in &labels {
            out.insert((*label).to_owned(), row[*label].clone());
        }
        out.insert("trades".into(), row["trades"].clone());
        out.insert(
            "expected_trades".into(),
            number(found.map_or(0.0, |g| g.weights.iter().sum())),
        );
        let mut figures = Map::new();
        for (name, stat) in &spec.stats {
            let mine = row[name.as_str()].as_f64();
            let theirs = found.and_then(|g| weighted_figure(stat, g).as_f64());
            figures.insert(
                name.clone(),
                json!({
                    "strategy": row[name.as_str()].clone(),
                    "expected": theirs.map_or(Value::Null, number),
                    "difference": match (mine, theirs) {
                        (Some(x), Some(m)) => number(x - m),
                        _ => Value::Null,
                    },
                }),
            );
        }
        out.insert("figures".into(), Value::Object(figures));
        shown.push(Value::Object(out));
    }
    let across = across_over(spec, &shown);
    let mut out = json!({
        "of": "the shown groups of the table beside the same groups of the expectation: the trades of every candidate (qualified, the market's Exit not holding) on the days the strategy bought, each weighted by the strategy's buys that day over that day's candidates, with the same Exit, costs and period. No draw: `expected` is the mean over all the ways to pick the same number of candidates each day. `difference` is the strategy's minus it. `expected_trades` is the sum of the weights.",
        "rows": shown,
    });
    if !across.is_empty() {
        out["across"] = Value::Object(across);
    }
    out
}

/// The table: one row per group of `rows`, with the group's keys, its `trades` and its figures.
/// `conditions[i]` tells whether column `i` is a condition.
pub fn run(spec: &TradeStats, rows: &[StatRow], conditions: &[bool]) -> Value {
    let mut groups: Vec<(Vec<KeyValue>, Vec<&StatRow>)> = Vec::new();
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for row in rows {
        let keys: Vec<KeyValue> = spec
            .keys
            .iter()
            .map(|(_, key)| key_of(key, row, conditions))
            .collect();
        let id = Value::Array(keys.iter().map(|k| k.1.clone()).collect()).to_string();
        let at = *index.entry(id).or_insert_with(|| {
            groups.push((keys, Vec::new()));
            groups.len() - 1
        });
        groups[at].1.push(row);
    }
    // Without keys the table is the one row of all the trades, also when there are none.
    if spec.keys.is_empty() && groups.is_empty() {
        groups.push((Vec::new(), Vec::new()));
    }
    let mut table: Vec<(Vec<KeyValue>, Map<String, Value>)> = groups
        .into_iter()
        .map(|(keys, members)| {
            let mut out = Map::new();
            for ((label, _), key) in spec.keys.iter().zip(&keys) {
                out.insert(label.clone(), key.1.clone());
            }
            out.insert("trades".into(), json!(members.len()));
            for (name, stat) in &spec.stats {
                out.insert(name.clone(), figure(stat, &members));
            }
            (keys, out)
        })
        .collect();
    table.sort_by(|a, b| {
        a.0.iter()
            .zip(&b.0)
            .map(|(x, y)| order_values(x, y))
            .find(|o| *o != Ordering::Equal)
            .unwrap_or(Ordering::Equal)
    });
    if let Some((name, descending)) = &spec.order {
        let number_of = |row: &Map<String, Value>| row.get(name).and_then(Value::as_f64);
        table.sort_by(|a, b| {
            let (x, y) = (number_of(&a.1), number_of(&b.1));
            let by = match (x, y) {
                (Some(x), Some(y)) => x.total_cmp(&y),
                (None, None) => Ordering::Equal,
                // An unknown figure is last whichever way the groups are ordered.
                (None, Some(_)) => return Ordering::Greater,
                (Some(_), None) => return Ordering::Less,
            };
            if *descending { by.reverse() } else { by }
        });
    }
    let total = table.len();
    // `across` sums up every group, whatever `limit` shows.
    let across: Map<String, Value> = spec
        .across
        .iter()
        .map(|(name, how, figure)| {
            let values: Vec<Option<f64>> = table
                .iter()
                .map(|(_, row)| row.get(figure).and_then(Value::as_f64))
                .collect();
            (name.clone(), across_of(*how, &values))
        })
        .collect();
    let shown: Vec<Value> = table
        .into_iter()
        .take(spec.limit)
        .map(|(_, row)| Value::Object(row))
        .collect();
    let mut out = json!({
        "group_by": spec.keys.iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>(),
        "total_groups": total,
        "truncated": total > shown.len(),
        "rows": shown,
    });
    if !across.is_empty() {
        out["across"] = Value::Object(across);
    }
    out
}

#[cfg(test)]
mod weighted_tests {
    use super::{ExpectedTrades, StatRow, quantile, weighted_quantile};

    fn trade(ret: f64, sessions: f64) -> StatRow<'static> {
        StatRow {
            instrument: "A",
            buy_date: "2024-06-03",
            ret,
            sessions,
            open: false,
            drawdown: 0.0,
            runup: 0.0,
            close_drawdown: 0.0,
            cells: Vec::new(),
        }
    }

    /// Trades taken in as they end are read in the order they were bought in, each weighted by
    /// its decision day, and one whose day has no weight is left out.
    #[test]
    fn the_expectations_trades_come_back_in_the_order_they_were_bought_in() {
        let mut taken = ExpectedTrades::new(None, &[]);
        // Ended in another order than bought.
        taken.add(2, 20, &trade(0.3, 3.0));
        taken.add(0, 10, &trade(0.1, 1.0));
        taken.add(1, 10, &trade(0.2, 2.0));
        taken.add(3, 30, &trade(0.4, 4.0));
        let done = taken.finish(&|day| {
            if day == 30 {
                0.0
            } else {
                f64::from(day) / 10.0
            }
        });
        let seen: Vec<(f64, f64, f64)> = done.all().returns().collect();
        assert_eq!(seen, [(0.1, 1.0, 1.0), (0.2, 2.0, 1.0), (0.3, 3.0, 2.0)]);
    }

    #[test]
    fn a_weighted_quantile_with_every_weight_one_is_the_plain_quantile() {
        let values = [-3.0, -1.0, 0.5, 0.5, 2.0, 7.0, 9.0];
        let pairs: Vec<(f64, f64)> = values.iter().map(|v| (*v, 1.0)).collect();
        for p in [0.0, 0.05, 0.25, 0.5, 0.75, 0.95, 1.0] {
            let (a, b) = (weighted_quantile(&pairs, p), quantile(&values, p));
            assert!((a - b).abs() < 1e-12, "p={p}: {a} {b}");
        }
        // The same weight on every value is the same (only the ratios matter).
        let scaled: Vec<(f64, f64)> = values.iter().map(|v| (*v, 0.37)).collect();
        for p in [0.1, 0.5, 0.9] {
            assert!((weighted_quantile(&scaled, p) - quantile(&values, p)).abs() < 1e-12);
        }
    }

    #[test]
    fn more_weight_pulls_the_quantile_toward_the_value() {
        let light = [(0.0, 1.0), (1.0, 1.0), (10.0, 1.0)];
        let heavy = [(0.0, 1.0), (1.0, 8.0), (10.0, 1.0)];
        assert_eq!(weighted_quantile(&light, 0.5), 1.0);
        // The heavy middle value holds the median across more of the line.
        assert!(weighted_quantile(&heavy, 0.5) == 1.0);
        assert!(weighted_quantile(&heavy, 0.9) < weighted_quantile(&light, 0.9) + 1e-12);
        assert_eq!(weighted_quantile(&[(4.0, 2.0)], 0.3), 4.0);
    }
}
