//! The upper layer's templates (qql.md §6): `feature` and `condition` are written as one
//! `search` of the lower layer (with `tables`), so that their whole period is evaluated
//! once. The expanded search is returned with the result, for a person or the AI to read
//! and change.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::QqlError;

/// The most features of one `feature` template.
pub const MAX_FEATURES: usize = 20;

/// The most `by` items of a template.
pub const MAX_BY: usize = 3;

/// The forward horizon of `feature` when it does not say, and its buckets.
pub const DEFAULT_FEATURE_HORIZON: u64 = 20;
pub const DEFAULT_BUCKETS: u64 = 5;

/// The fields of the templates; the common ones are passed to the search as they are.
const COMMON: [&str; 4] = ["period", "universe", "inputs", "let"];
const FEATURE_FIELDS: [&str; 5] = ["features", "screen", "horizon", "buckets", "by"];
const CONDITION_FIELDS: [&str; 9] = [
    "screen",
    "condition",
    "exits",
    "horizons",
    "by",
    "seeds",
    "seed",
    "pool",
    "entry_risk",
];

/// The measure name of the forward excess return in `feature`.
const EXCESS: &str = "xr";

fn invalid(message: impl Into<String>) -> QqlError {
    QqlError::new("QQL_INVALID_QUERY", message)
}

fn invalid_name(message: impl Into<String>) -> QqlError {
    QqlError::new("QQL_INVALID_NAME", message)
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The template's fields checked against its own and the common ones.
fn fields<'q>(
    map: &'q Map<String, Value>,
    kind: &str,
    own: &[&str],
) -> Result<impl Fn(&str) -> &'q Value, QqlError> {
    if let Some(unknown) = map
        .keys()
        .find(|k| *k != "kind" && !COMMON.contains(&k.as_str()) && !own.contains(&k.as_str()))
    {
        return Err(invalid(format!(
            "{kind} に知らない項目 `{unknown}` があります（{}, {}）",
            COMMON.join(", "),
            own.join(", ")
        )));
    }
    Ok(move |name: &str| map.get(name).unwrap_or(&Value::Null))
}

/// The common fields of the search: `period`, `universe`, `inputs`, `let`.
fn common(map: &Map<String, Value>) -> Map<String, Value> {
    let mut search = Map::new();
    search.insert("kind".into(), json!("search"));
    for name in COMMON {
        if let Some(value) = map.get(name).filter(|v| !v.is_null()) {
            search.insert(name.into(), value.clone());
        }
    }
    search
}

/// `by`: at most [`MAX_BY`] `group_by` items, each giving tables of its own.
fn by(value: &Value) -> Result<Vec<String>, QqlError> {
    let items = match value {
        Value::Null => return Ok(Vec::new()),
        Value::Array(items) if items.len() <= MAX_BY => items,
        _ => {
            return Err(invalid(format!(
                "by は group_by の項目（year(date)、regime(条件) など）の{MAX_BY}個までの配列です"
            )));
        }
    };
    items
        .iter()
        .map(|v| match v {
            Value::String(s) if !s.trim().is_empty() => Ok(s.trim().to_owned()),
            _ => Err(invalid("by の要素は空でない文字列です")),
        })
        .collect()
}

fn condition(value: &Value, field: &str, required: bool) -> Result<Option<String>, QqlError> {
    match value {
        Value::Null if !required => Ok(None),
        Value::String(s) if !s.trim().is_empty() => Ok(Some(s.trim().to_owned())),
        _ => Err(invalid(format!("{field} は条件式の文字列です"))),
    }
}

fn integer(value: &Value, field: &str, default: u64, range: (u64, u64)) -> Result<u64, QqlError> {
    match value {
        Value::Null => Ok(default),
        v => match v.as_u64() {
            Some(n) if (range.0..=range.1).contains(&n) => Ok(n),
            _ => Err(invalid(format!(
                "{field} は{}以上{}以下の整数です",
                range.0, range.1
            ))),
        },
    }
}

/// The rows of a template's tables: fixed, so that the expanded searches (and their ids) stay.
const TEMPLATE_LIMIT: usize = 1000;

/// One table of the expanded search's `tables`.
fn table(name: String, group_by: Vec<String>, agg: &Map<String, Value>) -> Value {
    json!({"name": name, "group_by": group_by, "agg": agg, "limit": TEMPLATE_LIMIT})
}

/// `feature`: per feature, the daily rank correlation with the forward excess return
/// (`rank_corr`, its t on days that do not overlap) and the daily mean of the forward
/// excess return per bucket; over the whole period and per `by` item.
///
/// The search: `let` = `let` and `features`, `where` = `screen`, `measure` =
/// `xr: fwd_excess(horizon)`; its own table (no `group_by`) and one per `by` item hold
/// `n`, `days`, `ic_<f>` and `t_<f>`; table `q_<f>` (`bucket(f, buckets)`) and
/// `q_<f>_by<k>` (with `by` item k) hold `n` and `q` (`daily_mean(xr)`).
fn feature(map: &Map<String, Value>) -> Result<Expansion, QqlError> {
    let field = fields(map, "feature", &FEATURE_FIELDS)?;
    let features = match field("features") {
        Value::Object(f) if !f.is_empty() && f.len() <= MAX_FEATURES => f,
        _ => {
            return Err(invalid(format!(
                "features は名前から式への1〜{MAX_FEATURES}個のobjectです"
            )));
        }
    };
    let horizon = integer(
        field("horizon"),
        "horizon",
        DEFAULT_FEATURE_HORIZON,
        (1, crate::MAX_HORIZON as u64),
    )?;
    let buckets = integer(field("buckets"), "buckets", DEFAULT_BUCKETS, (2, 100))?;
    let by = by(field("by"))?;
    let mut search = common(map);
    let mut lets = field("let").as_object().cloned().unwrap_or_default();
    for (name, text) in features {
        if !valid_name(name) || name == EXCESS {
            return Err(invalid_name(format!(
                "features の名前 `{name}` は英字か_で始まる英数字と_で、`{EXCESS}` 以外です"
            )));
        }
        if lets.insert(name.clone(), text.clone()).is_some() {
            return Err(invalid_name(format!(
                "`{name}` が let と features の両方にあります"
            )));
        }
    }
    search.insert("let".into(), Value::Object(lets));
    if let Some(screen) = condition(field("screen"), "screen", false)? {
        search.insert("where".into(), json!(screen));
    }
    search.insert(
        "measure".into(),
        json!({ EXCESS: format!("fwd_excess({horizon})") }),
    );
    let mut ic = Map::new();
    ic.insert("n".into(), json!("count()"));
    ic.insert("days".into(), json!("days()"));
    for name in features.keys() {
        ic.insert(
            format!("ic_{name}"),
            json!(format!("rank_corr({name}, {EXCESS})")),
        );
        ic.insert(
            format!("t_{name}"),
            json!(format!(
                "t_nonoverlap(rank_corr({name}, {EXCESS}), {horizon})"
            )),
        );
    }
    search.insert("agg".into(), Value::Object(ic.clone()));
    let mut tables = Vec::new();
    for (k, item) in by.iter().enumerate() {
        tables.push(table(format!("ic_by{k}"), vec![item.clone()], &ic));
    }
    let mut quantiles = Map::new();
    quantiles.insert("n".into(), json!("count()"));
    quantiles.insert("q".into(), json!(format!("daily_mean({EXCESS})")));
    for name in features.keys() {
        let bucket = format!("bucket({name}, {buckets})");
        tables.push(table(format!("q_{name}"), vec![bucket.clone()], &quantiles));
        for (k, item) in by.iter().enumerate() {
            tables.push(table(
                format!("q_{name}_by{k}"),
                vec![bucket.clone(), item.clone()],
                &quantiles,
            ));
        }
    }
    if tables.len() > crate::query::MAX_TABLES {
        return Err(invalid(format!(
            "表が{}個になります（{}個まで）。features か by を減らしてください",
            tables.len(),
            crate::query::MAX_TABLES
        )));
    }
    if !tables.is_empty() {
        search.insert("tables".into(), Value::Array(tables));
    }
    let mut given = Map::new();
    given.insert("features".into(), Value::Object(features.clone()));
    if let Some(screen) = condition(field("screen"), "screen", false)? {
        given.insert("screen".into(), json!(screen));
    }
    given.insert("horizon".into(), json!(horizon));
    given.insert("buckets".into(), json!(buckets));
    given.insert("by".into(), json!(by));
    Ok(Expansion {
        kind: "feature",
        search: Value::Object(search),
        given,
        features: features.keys().cloned().collect(),
    })
}

/// `condition`: the rows where the screen and the condition hold, measured by each exit
/// (`exit_return`) and forward horizon (`fwd_return`, `fwd_excess`), against the same
/// count of rows drawn at random from the screen on the same day (`sample_matched`).
///
/// The search: `where` = `(screen) & (condition)`, `exits` = `exits`, `measure` = per exit
/// `<e>: exit_return(<e>)` and per horizon `r<h>: fwd_return(h)` and `x<h>:
/// fwd_excess(h)`, `sample_matched` = `{pool: screen, seeds, seed}`; its own table (no
/// `group_by`) and one per `by` item (`by<k>`) hold `n`, `days` and per measure `m`:
/// `m_n` (`known`), `m_mean`, `m_daily` (`daily_mean`), `m_median`, `m_win`, `m_t`
/// (`t_nonoverlap` of the daily mean over the measure's horizon), `m_random`
/// (`matched(mean)`), `m_random_daily`, `m_random_sd`, `m_random_p05` / `m_random_p95`
/// (the seeds' 5% and 95% points of the mean); with `pool: true` (every row of the screen
/// is followed: slower), also `m_pool` (`pool(daily_mean)`), `m_pool_n` (`pool(known)`),
/// `m_excess` (`daily_excess`) and `m_excess_t` (its `t_nonoverlap`).
fn condition_template(map: &Map<String, Value>) -> Result<Expansion, QqlError> {
    let field = fields(map, "condition", &CONDITION_FIELDS)?;
    let cond = condition(field("condition"), "condition", true)?.expect("required");
    let screen = condition(field("screen"), "screen", false)?;
    let exits = match field("exits") {
        Value::Null => Map::new(),
        Value::Object(e) => e.clone(),
        _ => return Err(invalid("exits は名前から出口へのobjectです")),
    };
    let horizons: Vec<u64> = match field("horizons") {
        Value::Null => Vec::new(),
        Value::Array(items) => items
            .iter()
            .map(|v| {
                v.as_u64()
                    .filter(|h| (1..=crate::MAX_HORIZON as u64).contains(h))
                    .ok_or_else(|| {
                        invalid(format!(
                            "horizons は1以上{}以下の整数の配列です",
                            crate::MAX_HORIZON
                        ))
                    })
            })
            .collect::<Result<_, _>>()?,
        _ => return Err(invalid("horizons は整数の配列です")),
    };
    if exits.is_empty() && horizons.is_empty() {
        return Err(invalid("condition には exits か horizons が必要です"));
    }
    let seeds = integer(
        field("seeds"),
        "seeds",
        crate::query::DEFAULT_SEEDS as u64,
        (2, crate::query::MAX_SEEDS as u64),
    )?;
    let seed = match field("seed") {
        Value::Null => 0,
        v => v
            .as_u64()
            .ok_or_else(|| invalid("seed は0以上の整数です"))?,
    };
    let pool = match field("pool") {
        Value::Null => false,
        Value::Bool(b) => *b,
        _ => return Err(invalid("pool は true か false です")),
    };
    let entry_risk = match field("entry_risk") {
        Value::Null => false,
        Value::Bool(b) => *b,
        _ => return Err(invalid("entry_risk は true か false です")),
    };
    if entry_risk && horizons.is_empty() {
        return Err(invalid("entry_risk には horizons が必要です"));
    }
    let by = by(field("by"))?;
    let mut search = common(map);
    search.insert(
        "where".into(),
        json!(match &screen {
            Some(screen) => format!("({screen}) & ({cond})"),
            None => cond.clone(),
        }),
    );
    // Each measure and the horizon its t counts non-overlapping days over.
    let mut measures: BTreeMap<String, (String, u64)> = BTreeMap::new();
    for (name, spec) in &exits {
        let horizon = spec.get("horizon").and_then(Value::as_u64).unwrap_or(1);
        measures.insert(name.clone(), (format!("exit_return({name})"), horizon));
    }
    for h in &horizons {
        for (prefix, function) in [("r", "fwd_return"), ("x", "fwd_excess")] {
            let name = format!("{prefix}{h}");
            if exits.contains_key(&name) {
                return Err(invalid_name(format!(
                    "出口の名前 `{name}` は horizons の列と重なります"
                )));
            }
            measures.insert(name, (format!("{function}({h})"), *h));
        }
    }
    // With `entry_risk`, per horizon `lo<h>: fwd_min_return(h)` (the worst unrealised loss
    // from the next open) and `lc<h>: fwd_min_vs_close(h)` (the lowest low over the
    // condition day's close), and `gap: open_gap()` (the next open over the condition day's close).
    if entry_risk {
        for h in &horizons {
            for (prefix, function) in [("lo", "fwd_min_return"), ("lc", "fwd_min_vs_close")] {
                let name = format!("{prefix}{h}");
                if exits.contains_key(&name) {
                    return Err(invalid_name(format!(
                        "出口の名前 `{name}` は entry_risk の列と重なります"
                    )));
                }
                measures.insert(name, (format!("{function}({h})"), *h));
            }
        }
        if exits.contains_key("gap") {
            return Err(invalid_name(
                "出口の名前 `gap` は entry_risk の列と重なります".to_owned(),
            ));
        }
        measures.insert("gap".into(), ("open_gap()".into(), 1));
    }
    if !exits.is_empty() {
        search.insert("exits".into(), Value::Object(exits));
    }
    search.insert(
        "measure".into(),
        Value::Object(
            measures
                .iter()
                .map(|(name, (text, _))| (name.clone(), json!(text)))
                .collect(),
        ),
    );
    search.insert(
        "sample_matched".into(),
        json!({"pool": screen, "seeds": seeds, "seed": seed}),
    );
    let mut agg = Map::new();
    agg.insert("n".into(), json!("count()"));
    agg.insert("days".into(), json!("days()"));
    for (m, (_, horizon)) in &measures {
        let horizon = (*horizon).max(1);
        for (suffix, text) in [
            ("n", format!("known({m})")),
            ("mean", format!("mean({m})")),
            ("daily", format!("daily_mean({m})")),
            ("median", format!("median({m})")),
            ("win", format!("win({m})")),
            ("t", format!("t_nonoverlap(daily_mean({m}), {horizon})")),
            ("random", format!("matched(mean({m}))")),
            ("random_daily", format!("matched(daily_mean({m}))")),
            ("random_sd", format!("matched_sd(mean({m}))")),
            ("random_p05", format!("matched_quantile(mean({m}), 0.05)")),
            ("random_p95", format!("matched_quantile(mean({m}), 0.95)")),
        ] {
            agg.insert(format!("{m}_{suffix}"), json!(text));
        }
        if pool {
            for (suffix, text) in [
                ("pool", format!("pool(daily_mean({m}))")),
                ("pool_n", format!("pool(known({m}))")),
                ("excess", format!("daily_excess({m})")),
                (
                    "excess_t",
                    format!("t_nonoverlap(daily_excess({m}), {horizon})"),
                ),
            ] {
                agg.insert(format!("{m}_{suffix}"), json!(text));
            }
        }
    }
    search.insert("agg".into(), Value::Object(agg.clone()));
    if !by.is_empty() {
        search.insert(
            "tables".into(),
            Value::Array(
                by.iter()
                    .enumerate()
                    .map(|(k, item)| table(format!("by{k}"), vec![item.clone()], &agg))
                    .collect(),
            ),
        );
    }
    let mut given = Map::new();
    if let Some(screen) = &screen {
        given.insert("screen".into(), json!(screen));
    }
    given.insert("condition".into(), json!(cond));
    given.insert("horizons".into(), json!(horizons));
    given.insert("by".into(), json!(by));
    given.insert("seeds".into(), json!(seeds));
    given.insert("seed".into(), json!(seed));
    given.insert("pool".into(), json!(pool));
    // Absent when off, so that the id of a query without it stays as it was.
    if entry_risk {
        given.insert("entry_risk".into(), json!(true));
    }
    Ok(Expansion {
        kind: "condition",
        search: Value::Object(search),
        given,
        features: Vec::new(),
    })
}

/// A template written as a search of the lower layer.
pub struct Expansion {
    kind: &'static str,
    /// The search (as a query, checked by [`crate::compile`]).
    pub search: Value,
    /// The template's own fields, every default written out.
    given: Map<String, Value>,
    /// The `let` names the template added (`feature`'s features).
    features: Vec<String>,
}

impl Expansion {
    /// The template's canonical form, from the canonical form of its search: `kind`, the
    /// search's `period`, `universe`, `inputs`, `let` (without the template's own names)
    /// and `exits`, and the template's fields with every default written out.
    pub fn canonical(&self, expanded: &Value) -> Value {
        let mut canonical = Map::new();
        canonical.insert("kind".into(), json!(self.kind));
        for name in ["period", "universe", "inputs"] {
            canonical.insert(name.into(), expanded[name].clone());
        }
        let mut lets = expanded["let"].as_object().cloned().unwrap_or_default();
        for name in &self.features {
            lets.remove(name);
        }
        canonical.insert("let".into(), Value::Object(lets));
        if let Some(exits) = expanded.get("exits") {
            canonical.insert("exits".into(), exits.clone());
        }
        for (k, v) in &self.given {
            canonical.insert(k.clone(), v.clone());
        }
        Value::Object(canonical)
    }
}

/// The search a template is written as, or `None` for a query of another kind.
pub fn expand(query: &Value) -> Result<Option<Expansion>, QqlError> {
    let Value::Object(map) = query else {
        return Ok(None);
    };
    match map.get("kind").and_then(Value::as_str) {
        Some("feature") => feature(map).map(Some),
        Some("condition") => condition_template(map).map(Some),
        _ => Ok(None),
    }
}
